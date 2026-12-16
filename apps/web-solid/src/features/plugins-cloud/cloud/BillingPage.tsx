// Settings → Billing in the hosted app: the plan, usage, phones and credits.
import { createEffect } from "solid-js";
import { PageTitle } from "../ui";
import { Hosting, Usage } from "./Billing";
import { ImageStorage } from "./Setup";
import { cloud, loadBilling } from "./state";

export function BillingPage() {
  createEffect(() => cloud.billing.loaded, loaded => { if (!loaded) void loadBilling(); });
  return (
    <div class="pc-page">
      <PageTitle title="Billing" subtitle="The workspace's Cloud plan, machine minutes and model credits." />
      <Hosting />
      <Usage />
      <ImageStorage />
    </div>
  );
}
