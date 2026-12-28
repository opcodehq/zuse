import { state } from "@/core/store";
import { agentLabel, titleCase } from "@/features/transcript/model";

/** How the agent and model of a link read: the model's name, else the agent's, which is known before anyone signs in. */
export function linkedRunName(agent: string | null, model: string | null) {
  if (model) return agentLabel({ harness: agent ?? "", model });
  return state.harnesses.find(row => row.id === agent)?.name ?? (agent ?? "").split("-").map(titleCase).join(" ");
}
