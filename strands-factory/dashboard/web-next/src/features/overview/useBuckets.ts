/**
 * The Overview's filter data: every open issue and PR that involves you, by reason, from GitHub
 * (browser token). Refreshes with the Needs-you reads while the page is visible.
 */
import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { useGitHub } from "../../github/GitHubContext";
import { getScope, subscribeScope } from "../../lib/scope";
import { BUCKETS_QUERY, bucketCounts, bucketVariables, cappedReasons, mergeBuckets, type BucketsResponse, type Reason, type ReasonRow } from "./buckets";
import { GITHUB_POLL_MS, message, useVisiblePoll } from "./useOverview";

export type BucketsState =
  | { status: "no-token" }
  | { status: "loading" }
  | { status: "ready"; rows: ReasonRow[]; counts: Record<Reason, number>; capped: Reason[] }
  | { status: "error"; error: string };

export interface BucketsModel {
  state: BucketsState;
  /** The token's GitHub login, once known. */
  login: string | null;
  orgs: string[];
  retry: () => void;
}

export function useBuckets(): BucketsModel {
  const { client, viewer, validating, tokenError } = useGitHub();
  const { orgs } = useSyncExternalStore(subscribeScope, getScope, getScope);
  const login = viewer?.login ?? null;
  const [state, setState] = useState<BucketsState>({ status: "loading" });
  const reqId = useRef(0);

  const load = useCallback(
    (fresh: boolean) => {
      if (!client || !login) return;
      const id = ++reqId.current;
      client
        .graphql<BucketsResponse>(BUCKETS_QUERY, bucketVariables(login, orgs), { fresh })
        .then((res) => {
          if (id === reqId.current) setState({ status: "ready", rows: mergeBuckets(res), counts: bucketCounts(res), capped: cappedReasons(res) });
        })
        .catch((e) => {
          // A failed refresh keeps what is on screen.
          if (id === reqId.current) setState((s) => (s.status === "ready" && fresh ? s : { status: "error", error: message(e) }));
        });
    },
    [client, login, orgs],
  );

  useEffect(() => {
    if (!client) setState({ status: "no-token" });
    else if (tokenError) setState({ status: "error", error: tokenError });
    else if (validating || !login) setState({ status: "loading" });
    else {
      setState({ status: "loading" });
      load(false);
    }
  }, [client, tokenError, validating, login, load]);

  useVisiblePoll(() => load(true), GITHUB_POLL_MS);

  const retry = () => {
    if (!client || !login) return;
    setState({ status: "loading" });
    load(true);
  };

  return { state, login, orgs, retry };
}
