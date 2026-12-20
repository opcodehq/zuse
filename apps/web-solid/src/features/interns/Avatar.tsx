import { createEffect, createMemo, createSignal, onSettled, Show } from "solid-js";
import type { Intern, InternAvatar } from "@/core/intern-types";
import { state } from "@/core/store";
import { deviceOnline } from "@/core/util";
import { indicatorFor } from "@/features/sidebar/model";
import { pref } from "@/features/settings/prefs";
import { attach } from "./mascot-clock";
import type { Activity } from "../transcript/turn-activity";
import { SIDE } from "./mascot-draw";
import { hash, type Mood } from "./mascot-motion";
import { colors, DEFAULT_COLORS, DEFAULT_MASCOTS, mascots } from "./mascots";
import { moodFor } from "./mood";

/** A stable avatar for a seed, as in the Rust `default_avatar`. */
export function defaultAvatar(seed: string): InternAvatar {
  const value = hash(seed);
  return {
    mascot: mascots[value % DEFAULT_MASCOTS]!.id,
    color: colors[(value >>> 8) % DEFAULT_COLORS]!.id,
  };
}
export const avatarOf = (intern: Intern) =>
  intern.config.avatar ?? defaultAvatar(intern.id);

/** The mood an Intern shows at `at`: chat statuses are staleness-gated exactly like the sidebar's dots. */
export function moodOf(intern: Intern, at: number): Mood {
  const status = (id: string) => {
    const chat = state.chats[id];
    return chat ? indicatorFor(chat, at) : undefined;
  };
  return moodFor(
    intern,
    deviceOnline(intern.config.homeDeviceId, at),
    status(intern.coordinatorChatId),
    intern.workers.flatMap(worker => status(worker.chatId) ?? []),
  );
}

/** An Intern's picture: its own image when it has a readable one, otherwise its mascot showing `mood`. */
export function Avatar(props: { avatar: InternAvatar; size?: number; image?: string; mood?: Mood; activity?: Activity }) {
  const [failed,setFailed]=createSignal(false);
  createEffect(()=>props.image,()=>{setFailed(false);});
  const image=()=>props.image && props.image.length<=96*1024 && /^data:image\/(png|jpeg);base64,[A-Za-z0-9+/=]+$/.test(props.image) && !failed() ? props.image : null;
  return <Show when={image()} fallback={<Mascot avatar={props.avatar} size={props.size ?? 20} mood={props.mood ?? "awake"} activity={props.activity} />}>{src=><img class="zp-avatar zp-avatar-image" src={src()} alt="" width={props.size ?? 20} height={props.size ?? 20} onError={()=>setFailed(true)} />}</Show>;
}

function Mascot(props: { avatar: InternAvatar; size: number; mood: Mood; activity?: Activity }) {
  let svg!: SVGSVGElement;
  const mascot = createMemo(() => mascots.find(m => m.id === props.avatar.mascot) ?? mascots[0]!);
  const color = createMemo(() => colors.find(c => c.id === props.avatar.color) ?? colors[0]!);
  let face: ReturnType<typeof attach> | undefined;
  onSettled(() => {
    face = attach(svg, mascot(), color().body, props.mood, props.activity, pref("mascotStyle"));
    return () => face?.detach();
  });
  createEffect(() => [mascot(), color().body, props.mood, props.activity, pref("mascotStyle")] as const, args => face?.update(...args));
  return (
    <svg ref={svg} class="zp-avatar zp-mascot" data-mood={props.mood} data-mascot={mascot().id} viewBox={`${-SIDE / 2} ${-SIDE / 2} ${SIDE} ${SIDE}`} width={props.size} height={props.size} aria-hidden="true" />
  );
}
