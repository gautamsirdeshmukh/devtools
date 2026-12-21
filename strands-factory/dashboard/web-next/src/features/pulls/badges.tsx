/** Tags shared by the pull request screens: state, review decision, checks, reviews, mergeability. */
import type { CiState, PullDetail, PullState, ReviewDecision, ReviewState } from "./data";
import { SpecTag } from "./parts";
import { ciTag, decisionTag, pullStateTag, reviewStateTag } from "./view";

export function StateTag({ state }: { state: PullState }) {
  return <SpecTag spec={pullStateTag(state)} />;
}

export function DecisionTag({ decision }: { decision: ReviewDecision }) {
  return <SpecTag spec={decisionTag(decision)} />;
}

export function ChecksTag({ ci }: { ci: CiState }) {
  return <SpecTag spec={ciTag(ci)} />;
}

export function ReviewStateTag({ state }: { state: ReviewState | "REQUESTED" }) {
  return <SpecTag spec={reviewStateTag(state)} />;
}

/** Only a conflict is worth a tag; GitHub's UNKNOWN (still computing) and MERGEABLE show nothing. */
export function MergeableTag({ mergeable }: { mergeable: PullDetail["mergeable"] }) {
  return mergeable === "CONFLICTING" ? <SpecTag spec={{ tone: "failed", label: "Conflicts" }} /> : null;
}
