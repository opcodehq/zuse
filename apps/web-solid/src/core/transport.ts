// A transport moves RPC text frames. Paired encrypted transports implement the same contract.
import { createOrderedFrameReceiver, withRpcCompression } from "./rpc-compression";

export interface Transport {
  /** Resolves once the transport can send; rejects if it cannot open. */
  open(): Promise<void>;
  send(text: string): void;
  close(): void;
  onMessage: ((text: string) => void) | null;
  /** Fired once when an open transport is lost. */
  onClose: ((reason: string) => void) | null;
}

/** The owner's cookie-authenticated socket on the page's own origin. */
export class OwnerTransport implements Transport {
  onMessage: ((text: string) => void) | null = null;
  onClose: ((reason: string) => void) | null = null;
  private socket: WebSocket | null = null;
  private receiver: ReturnType<typeof createOrderedFrameReceiver> | null = null;

  constructor(private readonly url = ownerSocketUrl()) {}

  open(): Promise<void> {
    return new Promise((resolve, reject) => {
      const socket = new WebSocket(this.url);
      socket.binaryType = "arraybuffer";
      this.socket = socket;
      let opened = false;
      const receiver = createOrderedFrameReceiver({
        onText: (text) => this.onMessage?.(text),
        onError: (error) => {
          if (this.socket !== socket) return;
          this.socket = null;
          this.receiver = null;
          socket.onclose = null;
          socket.onmessage = null;
          socket.close();
          if (!opened) reject(error);
          else this.onClose?.(error.message || "Connection closed");
        },
      });
      this.receiver = receiver;
      socket.onopen = () => {
        opened = true;
        resolve();
      };
      socket.onmessage = (event) => {
        receiver.push(event.data);
      };
      socket.onclose = (event) => {
        receiver.close();
        if (this.receiver === receiver) this.receiver = null;
        if (!opened) reject(new Error("Could not reach the engine"));
        else this.onClose?.(event.reason || "Connection closed");
        if (this.socket === socket) this.socket = null;
      };
    });
  }

  send(text: string) {
    if (this.socket?.readyState !== WebSocket.OPEN) throw new Error("The engine is not connected");
    this.socket.send(text);
  }

  close() {
    const socket = this.socket;
    this.socket = null;
    this.receiver?.close();
    this.receiver = null;
    socket?.close();
  }
}

export function ownerSocketUrl(location: Location = window.location): string {
  const scheme = location.protocol === "https:" ? "wss" : "ws";
  return withRpcCompression(`${scheme}://${location.host}/api/rpc`);
}
