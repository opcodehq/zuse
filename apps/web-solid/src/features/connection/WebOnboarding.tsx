// Hosted entry: sign-in and first-run setup take the whole window until the account is ready.
import { hostedBrowser } from "@/core/auth";
import { signedIn } from "@/features/plugins-cloud/account";
import { Onboarding } from "@/features/plugins-cloud/cloud/Onboarding";
import { onboardingOpen } from "@/features/plugins-cloud/cloud/onboarding";
import type { JSX } from "@solidjs/web";
import { Show } from "solid-js";

export function WebOnboarding(props: { children: JSX.Element }) {
  const visible = () => hostedBrowser() && !location.hash.startsWith("#cloud=") && (!signedIn() || onboardingOpen());
  return <Show when={visible()} fallback={props.children}><Onboarding /></Show>;
}
