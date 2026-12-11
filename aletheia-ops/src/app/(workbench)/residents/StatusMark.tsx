import { INTEREST_STATUS_LABEL, type InterestStatus, type ResidencyDecision } from "@/domain/residents";
import { cx } from "@/lib/cx";

const TONE: Record<InterestStatus, string> = {
  new: "text-status-review",
  contacted: "text-authority",
  invited: "text-status-returned",
  applied: "text-status-approved",
  not_interested: "text-status-muted",
};

export function InterestMark({ status, className }: { status: InterestStatus; className?: string }) {
  return <span className={cx("text-meta font-semibold", TONE[status], className)}>{INTEREST_STATUS_LABEL[status]}</span>;
}

const DECISION_TONE: Record<ResidencyDecision, string> = { Pending: "text-status-review", Approved: "text-status-approved", Rejected: "text-status-muted" };

export function DecisionMark({ status, className }: { status: ResidencyDecision; className?: string }) {
  return <span className={cx("text-meta font-semibold", DECISION_TONE[status], className)}>{status === "Pending" ? "Waiting for a decision" : status}</span>;
}
