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
// A remote is stamped `host/owner/repo`; a host without a dot is an SSH alias, which names nothing.
const repository = (space: Space) => (/^[^/]*\.[^/]*\/[^/]+\/./.test(space.remoteRepository ?? "") ? repositoryLabel(space.remoteRepository!) : ownName(space));
const same = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();
/** What the Intern forms call a project, by the rule every client follows (`repository_labels` in crates/protocol):
 *  `owner/repo`, then its own name or its path in brackets where another project of its computer reads the same. */
export const projectLabel = (space: Space) => {
  const label = repository(space);
  const twins = Object.values(state.spaces).filter(s => s.id !== space.id && s.deviceId === space.deviceId && same(repository(s), label));
  if (!twins.length) return label;
  const own = ownName(space);
  return `${label} (${same(own, label) || twins.some(s => same(ownName(s), own)) ? space.path : own})`;
};
export const repositoryName = (row: InternRepository) => {
  const space = state.spaces[row.spaceId];
  return space ? projectLabel(space) : "Removed project";
};
