// One geometric icon per issue status, keyed by the status type so renamed labels keep their icon.
import type { IssueStatus } from "@/core/intern-types";
import "./status-icon.css";

export { ISSUE_STATUS_LABELS, ISSUE_STATUS_ORDER } from "./issue-status";

const RING = '<circle cx="8" cy="8" r="6" fill="none" stroke="currentColor" stroke-width="2"/>';
// Under way or waiting on someone: a ring with one quarter filled, as on desktop.
const QUARTER = `${RING}<path d="M8 8V3.5A4.5 4.5 0 0 0 3.5 8Z" fill="currentColor"/>`;
const SHAPES: Record<IssueStatus, string> = {
  needsYou: QUARTER,
  inReview: QUARTER,
  inProgress: QUARTER,
  blocked: RING,
  todo: RING,
  backlog: '<circle cx="8" cy="8" r="6.25" fill="none" stroke="currentColor" stroke-width="1.5" stroke-dasharray="2.45 2.45"/>',
  done: '<circle cx="8" cy="8" r="7" fill="currentColor"/><path class="status-icon-knock" d="M5.25 8.2l1.8 1.8 3.7-3.9" fill="none" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>',
  canceled: RING,
};

export const isIssueStatus = (status: string): status is IssueStatus => Object.hasOwn(SHAPES, status);

/** The icon's markup, for surfaces that build HTML strings (transcript chips). */
export function statusIconHtml(status: IssueStatus, size = 14) {
  return `<svg class="status-icon" data-status="${status}" width="${size}" height="${size}" viewBox="0 0 16 16" aria-hidden="true">${SHAPES[status]}</svg>`;
}

export function StatusIcon(props: { status: IssueStatus; size?: number; label?: string; class?: string }) {
  return (
    <svg
      class={["status-icon", props.class]}
      data-status={props.status}
      width={props.size ?? 14}
      height={props.size ?? 14}
      viewBox="0 0 16 16"
      role={props.label ? "img" : undefined}
      aria-label={props.label}
      aria-hidden={props.label ? undefined : "true"}
      // eslint-disable-next-line solid/no-innerhtml -- fixed shapes defined above
      innerHTML={SHAPES[props.status]}
    />
  );
}
