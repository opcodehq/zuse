import { MiddleFilename } from "./MiddleFilename";
import { attachmentName, attachmentSize } from "./attachmentName";

export function AttachmentDetails(props: { name: string; size?: number; status?: string }) {
  const name = () => attachmentName(props.name);
  return <span class="attachment-details">
    <MiddleFilename name={name().stem} title={props.name} />
    <span class="attachment-meta" title={props.name}>
      {props.status || props.size !== undefined ? <><span class="attachment-status">{props.status ?? attachmentSize(props.size!)}</span><span class="attachment-meta-separator"> · </span></> : null}
      <span class="attachment-type" data-long={name().type.length > 4 ? "true" : undefined}>{name().type}</span>
    </span>
  </span>;
}
