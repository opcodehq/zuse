import { readCloudTarget, type CloudTarget } from "@/features/connection/cloud";

/** The cloud computer this page shows, when it is a cloud chat's own page. */
export const openCloud: CloudTarget | null = (() => {
  try { return readCloudTarget(); } catch { return null; }
})();
export const cloudParams = (target: CloudTarget) => ({ workspaceId: target.workspaceId, expectedAccountId: target.accountId, expectedOrganizationId: target.organizationId });
