import type { Zapper } from "@/core/zapper-types";
import type { Activity } from "../transcript/turn-activity";
import { Avatar, avatarOf } from "./Avatar";

export function LiveMascot(props: { owner: Zapper; activity: Activity }) {
  return (
    <span class="zp-live-face" aria-hidden="true" data-motion={props.activity}>
      <Avatar avatar={avatarOf(props.owner)} size={42} activity={props.activity} />
    </span>
  );
}
