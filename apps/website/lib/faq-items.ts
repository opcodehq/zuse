import type { WebsiteMessageKey } from "@zuse/i18n/website/types";

/** Visible home FAQ entries, in display order. Schema must use these same strings. */
export const FAQ_ITEMS: ReadonlyArray<{
	question: WebsiteMessageKey;
	answer: WebsiteMessageKey;
}> = [
	{
		question: "faq:what_is_zuse",
		answer: "faq:zuse_is_the_open_source_coding_agent_workspace_at_zuse_sh",
	},
	{
		question: "faq:is_zuse_free_or_open_source",
		answer: "faq:yes_zuse_is_open_source_under_the_agpl_3_0_license",
	},
	{
		question: "faq:which_agents_and_subscriptions_does_it_work_with",
		answer:
			"faq:zuse_ships_twelve_built_in_agent_integrations_plus_its_own_zuse_agent",
	},
	{
		question: "faq:where_do_agents_run",
		answer:
			"faq:agents_can_run_on_your_own_computer_or_in_isolated_zuse_cloud_computers",
	},
	{
		question: "faq:which_platforms_does_zuse_support",
		answer: "faq:the_desktop_app_ships_for_macos_windows_and_linux",
	},
	{
		question: "faq:how_is_zuse_different_from_a_single_agent_cli",
		answer: "faq:a_single_agent_cli_runs_one_provider_in_a_terminal",
	},
];
