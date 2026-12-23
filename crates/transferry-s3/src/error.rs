use std::io;

use aws_sdk_s3::config::http::HttpResponse;
use aws_sdk_s3::error::{DisplayErrorContext, ProvideErrorMetadata, SdkError};
use transferry_core::{Error, RemotePath};

pub(crate) fn s3_error<E>(path: &RemotePath, error: SdkError<E, HttpResponse>) -> Error
where
    E: ProvideErrorMetadata + std::error::Error + 'static,
{
    let SdkError::ServiceError(service_error) = &error else {
        // No usable answer: the host was not found, the TLS certificate is not trusted, the connection broke, ...
        return Error::Connection(DisplayErrorContext(&error).to_string());
    };
    let response = service_error.raw();
    let code = service_error.err().code().unwrap_or_default();
    // Answers to HEAD requests have no body, so there may be nothing but the status.
    let message = service_error.err().message().unwrap_or(code);

    match (code, response.status().as_u16()) {
        (
            "InvalidAccessKeyId" | "SignatureDoesNotMatch" | "ExpiredToken" | "InvalidToken" | "RequestTimeTooSkewed",
            _,
        )
        | (_, 401) => Error::Authentication(message.into()),
        ("PreconditionFailed", _) | (_, 412) => Error::AlreadyExists(path.clone()),
        (_, 301) => Error::Protocol(match response.headers().get("x-amz-bucket-region") {
            Some(region) => format!("{path}: the bucket is in the region {region}"),
            None => format!("{path}: the bucket is in another region"),
        }),
        (_, 403) => Error::PermissionDenied(path.clone()),
        (_, 404) => Error::NotFound(path.clone()),
        ("", status) => Error::Protocol(format!("{path}: the server answered with status {status}")),
        (code, _) => Error::Protocol(format!("{path}: {message} ({code})")),
    }
}

/// The status of the server's answer, if there was one.
pub(crate) fn status<E>(error: &SdkError<E, HttpResponse>) -> Option<u16> {
    error.raw_response().map(|response| response.status().as_u16())
}

/// Writers can only fail with an [`io::Error`], so keep at least the kind and the message.
pub(crate) fn io_error(error: Error) -> io::Error {
    let kind = match &error {
        Error::Io(_) => {
            let Error::Io(error) = error else { unreachable!() };
            return error;
        }
        Error::NotFound(_) => io::ErrorKind::NotFound,
        Error::AlreadyExists(_) => io::ErrorKind::AlreadyExists,
        Error::PermissionDenied(_) | Error::Authentication(_) => io::ErrorKind::PermissionDenied,
        Error::Connection(_) => io::ErrorKind::ConnectionAborted,
        _ => io::ErrorKind::Other,
    };
    io::Error::new(kind, error.to_string())
}
