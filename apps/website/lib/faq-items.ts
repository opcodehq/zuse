import type { WebsiteMessageKey } from "@zuse/i18n/website/types";

/** Visible home FAQ entries, in display order. Schema must use these same strings. */
export const FAQ_ITEMS: ReadonlyArray<{
	question: WebsiteMessageKey;
	answer: WebsiteMessageKey;
}> = [
	{
		question: "faq:what_does_zuse_actually_do",
		answer:
			"faq:zuse_puts_your_coding_agents_repositories_terminals_files_and_diffs_in",
	},
	{
		question: "faq:what_happens_when_i_want_to_switch_agents",
		answer:
			"faq:you_choose_the_next_provider_instead_of_zuse_silently_routing_your_mes",
	},
	{
		question: "faq:which_agents_are_supported",
		answer:
			"faq:zuse_supports_seven_coding_agent_clis_in_one_workspace_connect_the_pro",
	},
	{
		question: "faq:do_i_need_my_own_api_keys_or_subscriptions",
		answer:
			"faq:yes_zuse_is_bring_your_own_keys_you_plug_in_your_own_provider_keys_or",
	},
	{
		question: "faq:is_my_code_or_data_sent_anywhere",
		answer:
			"faq:local_and_ssh_chats_stay_on_the_computers_you_choose_when_you_use_the",
	},
	{
		question: "faq:which_operating_systems_are_supported",
		answer:
			"faq:zuse_beta_ships_for_macos_and_x64_linux_the_download_button_selects_th",
	},
	{
		question: "faq:how_much_does_it_cost",
		answer:
			"faq:the_zuse_desktop_beta_is_available_now_and_uses_your_own_agent_subscri",
	},
	{
		question: "faq:can_i_run_multiple_agents_at_once",
		answer:
			"faq:yes_you_can_run_several_agents_in_parallel_each_in_its_own_chat_with_i",
	},
	{
		question: "faq:what_is_sub_agent_delegation",
		answer:
			"faq:a_lead_agent_can_spawn_sub_agents_to_handle_parts_of_a_task_including",
	},
];
