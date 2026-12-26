// A cloud Intern's computer shows in a frame; this is what the frame says to the app around it.
export const inCloudComputer = () => location.hash.startsWith("#cloud=");
export type HostMessage = { kind: "deleted"; internId: string } | { kind: "thread"; internId: string; chatId: string };
// The pre-rename channel and id field (`zapperId`), sent beside the current one: a frame and the app
// around it may come from builds on either side of the rename.
const CHANNEL = "zuse.cloud-zapper";
export const CHANNELS = [CHANNEL, "zuse.cloud-intern"];
export function tellHost(message: HostMessage) {
  if (inCloudComputer() && window.parent !== window) window.parent.postMessage({ channel: CHANNEL, ...message, zapperId: message.internId }, location.origin);
}
