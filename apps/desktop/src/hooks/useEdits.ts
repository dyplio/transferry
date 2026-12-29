import { useEffect, useState } from "react";
import { api, type EditInfo } from "../lib/api";

/** The remote files open in local apps, kept current by the backend. */
export function useEdits(): EditInfo[] {
  const [edits, setEdits] = useState<EditInfo[]>([]);

  useEffect(() => {
    let active = true;
    // Listen first: every event carries the whole list, so a later one simply wins.
    let heard = false;
    const unlisten = api.onEdits((current) => {
      heard = true;
      if (active) setEdits(current);
    });
    void api.listEdits().then((current) => {
      if (active && !heard) setEdits(current);
    });
    return () => {
      active = false;
      void unlisten.then((stop) => stop());
    };
  }, []);

  return edits;
}
