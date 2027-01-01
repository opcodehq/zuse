// Choices the Intern forms share.
import type { InternRepository } from "@/core/intern-types";
import type { Space } from "@/core/protocol";
import { repositoryLabel } from "@/core/paths";
import { state } from "@/core/store";

export const computerOptions = () => {
  const devices = Object.values(state.devices).map(d => ({ value: d.id, label: d.id === state.localDeviceId ? "This computer" : d.name ?? d.id, icon: "monitor" }));
  return !state.localDeviceId || devices.some(d => d.value === state.localDeviceId) ? devices : [{ value: state.localDeviceId, label: "This computer", icon: "monitor" }, ...devices];
};
const ownName = (space: Space) => space.name || space.path.split("/").at(-1) || space.path;
const repository = (space: Space) => (space.remoteRepository ? repositoryLabel(space.remoteRepository) : ownName(space));
/** `owner/repo`, so two projects of one name are told apart (crates/ui/src/shell/intern_forms.rs `space_name`).
 *  Where that is the same too, as for two checkouts of one repository, the project's own name or its path follows. */
export const projectLabel = (space: Space) => {
  const label = repository(space);
  const twins = Object.values(state.spaces).filter(s => s.id !== space.id && s.deviceId === space.deviceId && repository(s) === label);
  if (!twins.length) return label;
  return `${label} (${twins.some(s => ownName(s) === ownName(space)) ? space.path : ownName(space)})`;
};
export const repositoryName = (row: InternRepository) => {
  const space = state.spaces[row.spaceId];
  return space ? projectLabel(space) : "Removed project";
};
