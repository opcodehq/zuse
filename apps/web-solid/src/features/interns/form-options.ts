// Choices the Intern forms share.
import type { InternRepository } from "@/core/intern-types";
import { state } from "@/core/store";

export const computerOptions = () => {
  const devices = Object.values(state.devices).map(d => ({ value: d.id, label: d.id === state.localDeviceId ? "This computer" : d.name ?? d.id, icon: "monitor" }));
  return !state.localDeviceId || devices.some(d => d.value === state.localDeviceId) ? devices : [{ value: state.localDeviceId, label: "This computer", icon: "monitor" }, ...devices];
};
export const repositoryName = (row: InternRepository) => {
  const space = state.spaces[row.spaceId];
  return space ? space.name || space.path.split("/").at(-1) || space.path : "Removed project";
};
