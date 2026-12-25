// Hosted entry: sign-in and first-run setup take the whole window until the account is ready.
import { hostedBrowser } from "@/core/auth";
import { accountLoaded, signedIn } from "@/features/plugins-cloud/account";
import { FirstTask, Onboarding } from "@/features/plugins-cloud/cloud/Onboarding";
import { firstTaskOpen, manualOnboarding, onboardingOpen, onboardingReady } from "@/features/plugins-cloud/cloud/onboarding";
import { Tour } from "@/features/tour/Tour";
import { endEntry, entryFirst } from "./hosted-start";
import { StartScreen } from "./StartScreen";
import type { JSX } from "@solidjs/web";
import { createEffect, Show } from "solid-js";

export function WebOnboarding(props: { children: JSX.Element }) {
  const inCloud = () => location.hash.startsWith("#cloud=");
  const hosted = () => hostedBrowser() && !inCloud();
  const visible = () => (!inCloud() && manualOnboarding()) || (hosted() && (!signedIn() || onboardingOpen() || (entryFirst() && !onboardingReady())));
  createEffect(() => entryFirst() && signedIn() && onboardingReady(), done => { if (done) endEntry(); });
  return (
    <>
      <Show when={visible()} fallback={<>{props.children}<Show when={hosted() && firstTaskOpen()}><FirstTask /></Show></>}>
        {/* Until the account answers, nobody knows whether this is a sign-in, a first run or the app. */}
        <Show when={manualOnboarding() || entryFirst() || (accountLoaded() && onboardingReady())} fallback={<StartScreen />}><Onboarding /></Show>
      </Show>
      {/* Mounted beside onboarding: it starts when it sees onboarding finish. */}
      <Show when={hosted()}><Tour /></Show>
    </>
  );
}
