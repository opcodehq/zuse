// A key field can name a secret in 1Password instead of holding it (crates/protocol/src/secret_reference.rs).
// Its value is read on the computer that runs the agent and never reaches this page.
import { rpc } from "./connection";
import { M } from "./methods";
import { state } from "./store";
import { errorText } from "./util";

const CAPABILITY = "secret-references-v1";
const REFERENCE = /^(?:[A-Za-z0-9_-]+ )?\s*("?)op:\/\/.*\1\s*$/s;

/** Whether a key, header or variable holds a reference, after a scheme such as `Bearer` or not. */
export const holdsReference = (value: string) => REFERENCE.test(value.trim());

/** Why `values` can't go to `device`: an engine from before references would keep one as if it were the key. */
export function refuseReferences(values: string[], device?: string | null): { id: string; text: string } | null {
  if (!values.some(holdsReference) || state.devices[device ?? state.localDeviceId ?? ""]?.capabilities?.includes(CAPABILITY)) return null;
  return OUTDATED;
}

const OUTDATED = { id: "secrets-reference_outdated", text: "Update Zuse on this computer to use 1Password references." };

/** Asks `device` to read each reference in `values`: null when it can, else the first problem as a message id and English text. */
export async function checkReferences(values: string[], device?: string | null): Promise<{ id?: string; text: string } | null> {
  const refused = refuseReferences(values, device);
  if (refused) return refused;
  for (const value of values.filter(holdsReference)) {
    const reference = value.trim().replace(/^[A-Za-z0-9_-]+ /, "");
    try {
      const { problem, message } = await rpc.call<{ problem?: string; message?: string }>(M.CHECK_SECRET_REFERENCE, { reference, targetDeviceId: device ?? undefined });
      if (!problem) continue;
      const known = problem === "failed" ? undefined : `secrets-problem_${problem.replace(/[A-Z]/g, letter => `_${letter.toLowerCase()}`)}`;
      return { id: known, text: message ?? problem };
    } catch (error) {
      return { text: errorText(error) };
    }
  }
  return null;
}
