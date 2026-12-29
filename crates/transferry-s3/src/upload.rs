use std::io;
use std::pin::Pin;
use std::task::{Context, Poll, ready};

use aws_sdk_s3::Client;
use aws_sdk_s3::primitives::ByteStream;
use aws_sdk_s3::types::{CompletedMultipartUpload, CompletedPart};
use bytes::{Bytes, BytesMut};
use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use tokio::io::AsyncWrite;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_util::sync::{CancellationToken, DropGuard, PollSender};
use transferry_core::{Error, RemotePath, Result};

use crate::error::{io_error, s3_error, status};

/// S3 allows 10,000 parts, so this limits a file to 156 GiB. Parts cannot grow along the way, because some services
/// (Cloudflare R2) insist on parts of the same size.
const PART_SIZE: usize = 16 * 1024 * 1024;
const MAX_PARTS: i32 = 10_000;

/// Parts sent at the same time. Each one stays in memory until the server has it.
const CONCURRENT_PARTS: usize = 4;

const NOT_IMPLEMENTED: Option<u16> = Some(501);

/// The object an upload creates.
pub(crate) struct Target {
    pub path: RemotePath,
    pub bucket: String,
    pub key: String,
    /// Fail instead of replacing an object that appeared in the meantime.
    pub create_new: bool,
}

impl Target {
    /// Creates the whole object with one request.
    pub async fn put(&self, client: &Client, data: Bytes) -> Result<()> {
        let request = |if_none_match| {
            client
                .put_object()
                .bucket(&self.bucket)
                .key(&self.key)
                .set_content_type(self.content_type())
                .set_if_none_match(if_none_match)
                .body(ByteStream::from(data.clone()))
                .send()
        };
        let mut result = request(self.if_none_match()).await;
        // Some services (Backblaze B2) know no conditional writes. The caller has looked for an existing object before.
        if self.create_new && result.as_ref().is_err_and(|error| status(error) == NOT_IMPLEMENTED) {
            result = request(None).await;
        }
        result.map(drop).map_err(|error| s3_error(&self.path, error))
    }

    /// Creates the object from many parts that are sent side by side.
    async fn put_parts(
        &self,
        client: &Client,
        first: Bytes,
        pieces: mpsc::Receiver<Piece>,
        abandoned: &CancellationToken,
    ) -> Result<()> {
        let created = client
            .create_multipart_upload()
            .bucket(&self.bucket)
            .key(&self.key)
            .set_content_type(self.content_type())
            .send()
            .await
            .map_err(|error| s3_error(&self.path, error))?;
        let upload_id = created.upload_id().unwrap_or_default();

        let result = tokio::select! {
            biased;
            () = abandoned.cancelled() => Err(Error::Unsupported("continuing an abandoned upload")),
            result = async {
                let parts = self.send_parts(client, upload_id, first, pieces).await?;
                self.complete(client, upload_id, parts).await
            } => result,
        };
        if result.is_err() {
            // The parts are invisible, but they take up space and cost money until somebody deletes them.
            let _ = client
                .abort_multipart_upload()
                .bucket(&self.bucket)
                .key(&self.key)
                .upload_id(upload_id)
                .send()
                .await;
        }
        result
    }

    async fn send_parts(
        &self,
        client: &Client,
        upload_id: &str,
        first: Bytes,
        mut pieces: mpsc::Receiver<Piece>,
    ) -> Result<Vec<CompletedPart>> {
        let send = async |number: i32, data: Bytes| {
            let output = client
                .upload_part()
                .bucket(&self.bucket)
                .key(&self.key)
                .upload_id(upload_id)
                .part_number(number)
                .body(ByteStream::from(data))
                .send()
                .await
                .map_err(|error| s3_error(&self.path, error))?;
            let part = CompletedPart::builder().part_number(number);
            Ok::<_, Error>(part.set_e_tag(output.e_tag).build())
        };

        let mut number = 1;
        let mut sending = FuturesUnordered::from_iter([send(number, first)]);
        let mut parts = Vec::new();
        let mut complete = false;
        loop {
            tokio::select! {
                piece = pieces.recv(), if !complete && sending.len() < CONCURRENT_PARTS => {
                    let data = match piece {
                        Some(Piece::Part(data)) => data,
                        Some(Piece::Last(data)) => {
                            complete = true;
                            data
                        }
                        None => return Err(Error::Unsupported("continuing an abandoned upload")),
                    };
                    number += 1;
                    if number > MAX_PARTS {
                        return Err(Error::Unsupported("uploading files larger than 156 GiB"));
                    }
                    sending.push(send(number, data));
                }
                Some(part) = sending.next() => parts.push(part?),
                else => break,
            }
        }
        parts.sort_by_key(|part| part.part_number());
        Ok(parts)
    }

    async fn complete(&self, client: &Client, upload_id: &str, parts: Vec<CompletedPart>) -> Result<()> {
        let request = client
            .complete_multipart_upload()
            .bucket(&self.bucket)
            .key(&self.key)
            .upload_id(upload_id)
            .multipart_upload(CompletedMultipartUpload::builder().set_parts(Some(parts)).build());
        let mut result = request.clone().set_if_none_match(self.if_none_match()).send().await;
        if self.create_new && result.as_ref().is_err_and(|error| status(error) == NOT_IMPLEMENTED) {
            result = request.send().await;
        }
        result.map(drop).map_err(|error| s3_error(&self.path, error))
    }

    fn if_none_match(&self) -> Option<String> {
        self.create_new.then(|| "*".into())
    }

    /// Browsers go by it when they open an object, and S3 does not guess it.
    fn content_type(&self) -> Option<String> {
        mime_guess::from_path(&self.key).first_raw().map(Into::into)
    }
}

enum Piece {
    Part(Bytes),
    /// Completes the object.
    Last(Bytes),
}

/// Writes an object, which appears as a whole once the writer has been shut down. Dropping the writer before that
/// abandons the upload and leaves whatever was at the key untouched.
///
/// Collects the data into parts for a task that sends them, so that reading the source goes on in the meantime.
pub(crate) struct Upload {
    buffer: BytesMut,
    pieces: PollSender<Piece>,
    /// `None` once its result has been returned.
    task: Option<JoinHandle<Result<()>>>,
    _abandon: DropGuard,
}

impl Upload {
    pub fn start(client: Client, target: Target) -> Self {
        let (sender, pieces) = mpsc::channel(1);
        let abandoned = CancellationToken::new();
        Self {
            buffer: BytesMut::new(),
            pieces: PollSender::new(sender),
            _abandon: abandoned.clone().drop_guard(),
            task: Some(tokio::spawn(run(client, target, pieces, abandoned))),
        }
    }

    fn poll_send(&mut self, cx: &mut Context<'_>, piece: fn(Bytes) -> Piece) -> Poll<io::Result<()>> {
        if ready!(self.pieces.poll_reserve(cx)).is_ok() {
            let piece = piece(self.buffer.split().freeze());
            if self.pieces.send_item(piece).is_ok() {
                return Poll::Ready(Ok(()));
            }
        }
        // The task only stops listening early when the upload failed.
        ready!(self.poll_finished(cx))?;
        Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()))
    }

    fn poll_finished(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let Some(task) = &mut self.task else {
            return Poll::Ready(Ok(()));
        };
        let result = ready!(Pin::new(task).poll(cx));
        self.task = None;
        Poll::Ready(match result {
            Ok(result) => result.map_err(io_error),
            Err(error) => Err(io::Error::other(error)),
        })
    }
}

async fn run(
    client: Client,
    target: Target,
    mut pieces: mpsc::Receiver<Piece>,
    abandoned: CancellationToken,
) -> Result<()> {
    match pieces.recv().await {
        // Small enough for a single request.
        Some(Piece::Last(data)) => tokio::select! {
            biased;
            () = abandoned.cancelled() => Ok(()),
            result = target.put(&client, data) => result,
        },
        Some(Piece::Part(first)) => target.put_parts(&client, first, pieces, &abandoned).await,
        None => Ok(()),
    }
}

impl AsyncWrite for Upload {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, data: &[u8]) -> Poll<io::Result<usize>> {
        // Sent only once more data follows, because the last part has to be known as such.
        if self.buffer.len() == PART_SIZE {
            ready!(self.poll_send(cx, Piece::Part))?;
        }
        let length = data.len().min(PART_SIZE - self.buffer.len());
        self.buffer.extend_from_slice(&data[..length]);
        Poll::Ready(Ok(length))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if !self.pieces.is_closed() && self.task.is_some() {
            ready!(self.poll_send(cx, Piece::Last))?;
            self.pieces.close();
        }
        self.poll_finished(cx)
    }
}
