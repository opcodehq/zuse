import { signedIn } from "@/features/plugins-cloud/account";
import { inComputerFrame } from "./multi/model";

/** Account cloud chats are available outside workspace links and computer frames. */
export const cloudAvailable = () => signedIn() && !location.hash.startsWith("#cloud=") && !inComputerFrame();
