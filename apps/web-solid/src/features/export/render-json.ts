// JSON export. Attachments are names and types, with the path of its file inside the zip.
import { filePath, type ExportBlock, type ExportChat } from "./model";

export const EXPORT_FORMAT = "zuse-chat-export";
export const EXPORT_VERSION = 1;

const iso = (ms: number) => new Date(ms).toISOString();

function blockJson(block: ExportBlock, files: ReadonlyMap<string, string> | undefined) {
  if (block.kind !== "attachment") return block;
  const { name, mime } = block.attachment;
  return { kind: "attachment", name, mime, file: filePath(files, block.attachment) ?? undefined };
}

export function renderJson(chat: ExportChat, files?: ReadonlyMap<string, string>): string {
  return `${JSON.stringify(
    {
      format: EXPORT_FORMAT,
      version: EXPORT_VERSION,
      exportedAt: iso(chat.exportedAt),
      chat: { id: chat.id, title: chat.title },
      messages: chat.messages.map((message) => ({
        id: message.id,
        role: message.role,
        createdAt: iso(message.createdAt),
        status: message.status,
        blocks: message.blocks.map((block) => blockJson(block, files)),
      })),
    },
    null,
    2,
  )}\n`;
}
