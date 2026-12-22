/**
 * The last runs of every listed job, read once per page with a bounded number of reads in flight.
 * A job whose read fails maps to null (its card shows no history), so one bad read never blanks the list.
 */
import { useEffect, useRef, useState } from "react";
import { useApi } from "../../api/ApiContext";
import type { ScheduleRun } from "../../api/types";
import { STRIP_RUNS } from "./runs";

const PARALLEL = 4;
/** The API's longest window, so weekly jobs still fill their strip. */
const DAYS = 90;

export type RunsById = Record<string, ScheduleRun[] | null>;

export function useJobRuns(ids: string[]): RunsById {
  const api = useApi();
  const [runs, setRuns] = useState<RunsById>({});
  const asked = useRef(new Set<string>());
  const key = ids.join("\n");

  useEffect(() => {
    // Reads already asked for finish even if the page unmounts; their results are cached.
    const queue = key.split("\n").filter((id) => id && !asked.current.has(id));
    queue.forEach((id) => asked.current.add(id));
    const worker = async () => {
      for (let id = queue.shift(); id !== undefined; id = queue.shift()) {
        const got = await api.listScheduleRuns(id, { days: DAYS, limit: STRIP_RUNS }).then(
          (r) => r.runs,
          () => null,
        );
        setRuns((m) => ({ ...m, [id]: got }));
      }
    };
    void Promise.all(Array.from({ length: Math.min(PARALLEL, queue.length) }, worker));
  }, [api, key]);

  return runs;
}
