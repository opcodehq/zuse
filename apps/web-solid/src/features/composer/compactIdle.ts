// Whether the engine offers to compact the open chat: a long one its agent no longer has cached.
import { chatRequest } from "@/core/chat";
import { rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { state } from "@/core/store";
import { view } from "@/core/view";
import { createEffect, createSignal } from "solid-js";
import { openCloud } from "./cloudCatalog";

/** A cloud chat never asks: its computer would have to wake up to answer. */
export function useCompactOffer() {
  const [offered, setOffered] = createSignal(false);
  createEffect(() => [view.selectedChatId, state.epoch, state.connection.kind === "connected", !!openCloud] as const, ([chatId, , connected, cloud]) => {
    setOffered(false);
    if (!chatId || !connected || cloud) return;
    const watch = rpc.subscribe<{ offered: boolean }>(M.WATCH_COMPACT_IDLE_OFFER, chatRequest(chatId), (offer) => setOffered(offer.offered), () => setOffered(false));
    return () => watch.cancel();
  });
  return offered;
}
