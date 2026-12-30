import { SharedChat } from "./SharedChat";
import "@/shell/shell.css";
import "@/shell/theme";
import "@/shell/viewport";
import "@/ui/primitives.css";
import "@/ui/tokens.css";
import { render } from "@solidjs/web";

render(() => <SharedChat />, document.getElementById("root")!);
