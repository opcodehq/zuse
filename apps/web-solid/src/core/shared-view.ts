// The page behind a chat link shows one chat and has no engine to ask, so it offers no actions.
import { createSignal } from "solid-js";

const [viewOnly, setViewOnly] = createSignal(false, { ownedWrite: true });
export { setViewOnly, viewOnly };
