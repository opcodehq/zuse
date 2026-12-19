// Hosted entry: sign-in and first-run setup take the whole window until the account is ready.
import { hostedBrowser } from "@/core/auth";
import { signedIn } from "@/features/plugins-cloud/account";
import { FirstTask, Onboarding } from "@/features/plugins-cloud/cloud/Onboarding";
import { firstTaskOpen, manualOnboarding, onboardingOpen } from "@/features/plugins-cloud/cloud/onboarding";
import { Tour } from "@/features/tour/Tour";
import type { JSX } from "@solidjs/web";
import { Show } from "solid-js";

export function WebOnboarding(props: { children: JSX.Element }) {
  const inCloud = () => location.hash.startsWith("#cloud=");
  const hosted = () => hostedBrowser() && !inCloud();
  const visible = () => (!inCloud() && manualOnboarding()) || (hosted() && (!signedIn() || onboardingOpen()));
  return (
    <>
      <Show when={visible()} fallback={<>{props.children}<Show when={hosted() && firstTaskOpen()}><FirstTask /></Show></>}>
        <Onboarding />
      </Show>
      {/* Mounted beside onboarding: it starts when it sees onboarding finish. */}
      <Show when={hosted()}><Tour /></Show>
    </>
  );
}
