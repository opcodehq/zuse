// Choices the Intern forms share.
import type { InternRepository } from "@/core/intern-types";
import type { Space } from "@/core/protocol";
import { repositoryLabel } from "@/core/paths";
import { state } from "@/core/store";

export const computerOptions = () => {
  const devices = Object.values(state.devices).map(d => ({ value: d.id, label: d.id === state.localDeviceId ? "This computer" : d.name ?? d.id, icon: "monitor" }));
  return !state.localDeviceId || devices.some(d => d.value === state.localDeviceId) ? devices : [{ value: state.localDeviceId, label: "This computer", icon: "monitor" }, ...devices];
};
/** `owner/repo`, so two projects of one name are told apart (crates/ui/src/shell/intern_forms.rs `space_name`). */
export const projectLabel = (space: Space) =>
  (space.remoteRepository ? repositoryLabel(space.remoteRepository) : space.name) || space.path.split("/").at(-1) || space.path;
export const repositoryName = (row: InternRepository) => {
  const space = state.spaces[row.spaceId];
  return space ? projectLabel(space) : "Removed project";
};
