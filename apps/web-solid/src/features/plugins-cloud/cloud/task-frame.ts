import type { Workspace } from "./types";

/**
 * The chat a cloud chat's page opens in its computer's frame. There the conversation is named by its session, the name
 * its computer and the server know it by; the workspace's own chat id names nothing on the computer.
 */
export const frameChat = (row: Pick<Workspace, "chatId" | "initialSessionId"> | null | undefined) => row?.initialSessionId || null;
