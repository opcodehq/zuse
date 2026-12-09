"use client";
import "./demo-theme.css";
import { HugeiconsIcon } from "@hugeicons/react";
import { DitherAvatar, DitherButton } from "./dither";
import {
	useWebsiteMessages,
	type WebsiteMessage,
} from "./messages";
import {
	Add01Icon,
	Analytics01Icon,
	ArrowDown01Icon,
	Cancel01Icon,
	CheckmarkCircle02Icon,
	FlashIcon,
	FolderAddIcon,
	Image01Icon,
	LayoutBottomIcon,
	LeftToRightListBulletIcon,
	Loading03Icon,
	Menu01Icon,
	Moon02Icon,
	MoreHorizontalIcon,
	Search01Icon,
	SidebarLeft01Icon,
	SidebarRight01Icon,
	Sun03Icon,
} from "@hugeicons/core-free-icons";
import {
	type FormEvent,
	type ReactNode,
	useCallback,
	useEffect,
	useRef,
	useState,
} from "react";
import { GITHUB_URL } from "@/lib/site";
import { cn } from "@/lib/utils";
import {
	branchFromPrompt,
	DEFAULT_FAVORITES,
	DEFAULT_MODEL_ID,
	type DemoThread,
	type Environment,
	MODELS,
	PROJECTS,
	type Reasoning,
	replyTo,
	SEED_THREADS,
	type Turn,
	titleFromPrompt,
} from "./demo-data";
import { DemoModelPicker, reasoningLabel } from "./demo-model-picker";
import {
	CompactMenuButton,
	DesktopIcon,
	IconButton,
	type MenuName,
	MenuPanel,
	MenuRow,
	ProjectAvatar,
	ProviderLogo,
	TrafficLights,
} from "./demo-primitives";
import { DemoTranscript } from "./demo-transcript";
import type { DesktopIconName } from "./desktop-icons";
import { InvadersHeader } from "./invaders-header";

type Access = "ask" | "auto" | "full";
type AssistantTurn = Extract<Turn, { role: "assistant" }>;
type MessageKey = Parameters<WebsiteMessage>[0];
type SourceTab = "prs" | "branches" | "issues";

const ACCESS_LEVELS: Access[] = ["ask", "auto", "full"];

const accessMeta: Record<
	Access,
	{ icon: DesktopIconName; label: MessageKey; description: MessageKey }
> = {
	ask: {
		icon: "accessAsk",
		label: "demo:ask_for_approval",
		description: "demo:ask_for_approval_description",
	},
	auto: {
		icon: "accessAuto",
		label: "demo:approve_for_me",
		description: "demo:approve_for_me_description",
	},
	full: {
		icon: "accessFull",
		label: "demo:full_access",
		description: "demo:full_access_description",
	},
};

/** How the seeded "working" thread finishes once someone opens it. */
const COMPOSER_FOCUS_FINISH: AssistantTurn = {
	role: "assistant",
	seconds: 61,
	steps: [
		{ kind: "search", count: 3, detail: "close_picker, focus handle" },
		{ kind: "read", count: 2, detail: "pickers.rs, composer.rs" },
		{ kind: "edit", count: 2, detail: "pickers.rs, composer_tests.rs" },
		{ kind: "commands", count: 2, detail: "cargo test -p ui composer" },
	],
	text: [
		"Escape closed the picker but left focus on its detached list, so keystrokes went nowhere. Closing any picker now hands focus back to the composer input.",
		"I added a test that opens the model picker, presses Escape and types. All composer tests pass.",
	],
	diff: { files: 2, additions: 18, deletions: 3 },
};

const getSourceRows = (t: WebsiteMessage) => ({
	prs: [
		{ label: "#248 Polish the chat landing", meta: "14m" },
		{ label: "#244 Add cloud environments", meta: "2h" },
	],
	branches: [
		{
			label: "feature/chat-landing",
			meta: t("demo:commits_ahead", { count: 3 }),
		},
		{
			label: "fix/composer-focus",
			meta: t("demo:commits_ahead", { count: 1 }),
		},
	],
	issues: [
		{
			label: t("demo:zus_184_composer_polish"),
			meta: t("demo:reasoning_high"),
		},
		{
			label: t("demo:zus_179_cloud_reconnect"),
			meta: t("demo:reasoning_medium"),
		},
	],
});

const getContinueThreads = (t: WebsiteMessage) =>
	[
		{
			title: t("demo:improve_the_chat_landing_background"),
			preview:
				"Keep the renderer composer unchanged and add the visual treatment behind it.",
		},
		{
			title: t("demo:generate_a_concise_semantic_branch_name"),
			preview:
				"Use the current diff and return a short branch name for the following task.",
		},
		{
			title: t("demo:review_the_current_implementation"),
			preview:
				"Inspect the changed files, identify regressions, and report only actionable findings.",
		},
	] as const;

const wait = (ms: number) =>
	new Promise<void>((resolve) => window.setTimeout(resolve, ms));

const threadTitle = (thread: DemoThread, t: WebsiteMessage) =>
	thread.titleKey ? t(thread.titleKey as MessageKey) : thread.title;

export function ZuseInteractiveDemo({
	embedded = false,
}: {
	embedded?: boolean;
}) {
	const { message: t } = useWebsiteMessages();

	const [theme, setTheme] = useState<"light" | "dark">("dark");
	const [project, setProject] = useState<string | null>("forkzero");
	const [environment, setEnvironment] = useState<Environment>("local");
	const [expandedProjects, setExpandedProjects] = useState(
		() => new Set(["forkzero"]),
	);
	const [pinnedOpen, setPinnedOpen] = useState(true);
	const [sidebarOpen, setSidebarOpen] = useState(true);
	const [starVisible, setStarVisible] = useState(false);
	const [modelId, setModelId] = useState(DEFAULT_MODEL_ID);
	const [defaultModelId, setDefaultModelId] = useState(DEFAULT_MODEL_ID);
	const [favorites, setFavorites] = useState<string[]>(DEFAULT_FAVORITES);
	const [reasoning, setReasoning] = useState<Reasoning>("high");
	const [access, setAccess] = useState<Access>("ask");
	const [useWorktree, setUseWorktree] = useState(true);
	const [planMode, setPlanMode] = useState(false);
	const [menu, setMenu] = useState<MenuName | null>(null);
	const [sourceTab, setSourceTab] = useState<SourceTab>("prs");
	const [source, setSource] = useState<string | null>(null);
	const [prompt, setPrompt] = useState("");
	const [threads, setThreads] = useState<DemoThread[]>(() =>
		structuredClone(SEED_THREADS),
	);
	const [selectedId, setSelectedId] = useState<string | null>(null);
	const [now, setNow] = useState(() => Date.now());
	const [mobileNavOpen, setMobileNavOpen] = useState(false);
	const shellRef = useRef<HTMLDivElement>(null);
	const inputRef = useRef<HTMLTextAreaElement>(null);
	const alive = useRef(true);
	const running = useRef(new Set<string>());
	const counter = useRef(0);

	// Start in the page's theme and follow the site toggle; the demo's own
	// toggle still flips it locally.
	useEffect(() => {
		const root = document.documentElement;
		const read = () => setTheme(root.classList.contains("dark") ? "dark" : "light");
		read();
		const observer = new MutationObserver(read);
		observer.observe(root, { attributes: true, attributeFilter: ["class"] });
		return () => observer.disconnect();
	}, []);

	useEffect(() => {
		alive.current = true;
		return () => {
			alive.current = false;
		};
	}, []);

	useEffect(() => {
		if (embedded) return;
		const previous = document.body.style.overflow;
		document.body.style.overflow = "hidden";
		return () => {
			document.body.style.overflow = previous;
		};
	}, [embedded]);

	useEffect(() => {
		const close = (event: PointerEvent) => {
			if (!shellRef.current?.contains(event.target as Node)) setMenu(null);
		};
		const closeWithKeyboard = (event: KeyboardEvent) => {
			if (event.key === "Escape") setMenu(null);
		};
		document.addEventListener("pointerdown", close);
		document.addEventListener("keydown", closeWithKeyboard);
		return () => {
			document.removeEventListener("pointerdown", close);
			document.removeEventListener("keydown", closeWithKeyboard);
		};
	}, []);

	const selected = threads.find((thread) => thread.id === selectedId) ?? null;
	const selectedWorking = selected?.status === "working";

	// Ticks the clock that running replies derive their timers from; each
	// reply keeps its own start time, so switching threads never resets one.
	useEffect(() => {
		if (!selectedWorking) return;
		const tick = () => setNow(Date.now());
		const first = window.setTimeout(tick, 0);
		const id = window.setInterval(tick, 1000);
		return () => {
			window.clearTimeout(first);
			window.clearInterval(id);
		};
	}, [selectedWorking]);

	const updateThread = useCallback(
		(id: string, change: (thread: DemoThread) => DemoThread) =>
			setThreads((all) =>
				all.map((thread) => (thread.id === id ? change(thread) : thread)),
			),
		[],
	);

	/** Plays a reply into a thread: steps arrive one by one, then the text
	 * streams in, the way an agent turn reads in the app. */
	const playReply = useCallback(
		async (id: string, final: AssistantTurn, keepSteps = 0, elapsed = 0) => {
			if (running.current.has(id)) return;
			running.current.add(id);
			const setPending = (turn: AssistantTurn) =>
				updateThread(id, (thread) => {
					const turns = [...thread.turns];
					const last = turns.at(-1);
					if (last?.role === "assistant" && last.pending) {
						turns[turns.length - 1] = turn;
					} else {
						turns.push(turn);
					}
					return { ...thread, status: "working", turns };
				});
			const pending: AssistantTurn = {
				...final,
				steps: final.steps.slice(0, keepSteps),
				text: [],
				pending: true,
				seconds: elapsed,
				startedAt: Date.now() - elapsed * 1000,
			};
			setPending(pending);
			await wait(700);
			for (let i = keepSteps; i < final.steps.length; i++) {
				if (!alive.current) return;
				setPending({ ...pending, steps: final.steps.slice(0, i + 1) });
				await wait(650);
			}
			const full = final.text.join("\n\n");
			// ~12 characters per 32ms reads as streaming without re-rendering
			// the whole demo every frame.
			for (let shown = 0; shown < full.length; shown += 12) {
				if (!alive.current) return;
				setPending({
					...pending,
					steps: final.steps,
					text: full.slice(0, shown).split("\n\n"),
				});
				await wait(32);
			}
			if (!alive.current) return;
			updateThread(id, (thread) => {
				const turns = [...thread.turns];
				turns[turns.length - 1] = final;
				return { ...thread, status: { time: t("demo:now") }, turns };
			});
			running.current.delete(id);
		},
		[t, updateThread],
	);

	const activeModel = MODELS.find((m) => m.id === modelId) ?? MODELS[0];
	const ComposerHeading = embedded ? "h2" : "h1";
	const toggleTheme = () =>
		setTheme((current) => (current === "dark" ? "light" : "dark"));
	const toggleMenu = (name: MenuName) =>
		setMenu((current) => (current === name ? null : name));
	const selectProject = (name: string | null) => {
		setProject(name);
		if (name) setExpandedProjects((current) => new Set(current).add(name));
		else setSource(null);
		setMenu(null);
	};
	const openThread = (thread: DemoThread) => {
		setSelectedId(thread.id);
		setMenu(null);
		setMobileNavOpen(false);
		const name = thread.project;
		if (name) {
			setProject(name);
			setExpandedProjects((current) => new Set(current).add(name));
		}
		const last = thread.turns.at(-1);
		if (thread.id === "composer-focus" && last?.role === "assistant" && last.pending) {
			void playReply(thread.id, COMPOSER_FOCUS_FINISH, 2, last.seconds);
		}
	};
	const newThread = () => {
		setSelectedId(null);
		setPrompt("");
		setMenu(null);
		setMobileNavOpen(false);
		// A new thread starts on the saved default model.
		setModelId(defaultModelId);
		window.requestAnimationFrame(() => inputRef.current?.focus());
	};

	const submit = (event: FormEvent) => {
		event.preventDefault();
		const text = prompt.trim();
		if (text.length === 0) return;
		if (selected) {
			if (selected.status === "working") return;
			setPrompt("");
			setMenu(null);
			updateThread(selected.id, (thread) => ({
				...thread,
				turns: [...thread.turns, { role: "user", text }],
			}));
			void playReply(selected.id, replyTo(text, selected.project));
			return;
		}
		setPrompt("");
		setMenu(null);
		counter.current += 1;
		const id = `new-${counter.current}`;
		const thread: DemoThread = {
			id,
			title: titleFromPrompt(text),
			project,
			branch: branchFromPrompt(project, text),
			environment,
			provider: activeModel.provider,
			status: "working",
			turns: [{ role: "user", text }],
		};
		setThreads((all) => [thread, ...all]);
		if (project) {
			setExpandedProjects((current) => new Set(current).add(project));
		}
		setSelectedId(id);
		void playReply(id, replyTo(text, project));
	};

	const sendEnabled = prompt.trim().length > 0 && !selectedWorking;

	const composerBottomRow = (
		<div className="relative z-30 flex h-12 items-center justify-between gap-2 px-2.5 pb-1">
			<div className="flex min-w-0 items-center gap-0.5 sm:gap-1">
				<IconButton
					label={t("demo:add_files_and_more")}
					menuId="add"
					pressed={menu === "add"}
					onClick={() => toggleMenu("add")}
				>
					<DesktopIcon name="plus" size={16} />
				</IconButton>
				{menu === "add" && (
					<MenuPanel anchorId="add" side="left" className="w-48">
						<MenuRow
							icon={<HugeiconsIcon icon={Image01Icon} size={14} />}
							onClick={() => setMenu(null)}
						>
							{t("demo:attach_images")}
						</MenuRow>
						<MenuRow
							selected={planMode}
							icon={<HugeiconsIcon icon={LeftToRightListBulletIcon} size={14} />}
							onClick={() => {
								setPlanMode((current) => !current);
								setMenu(null);
							}}
						>
							{t("demo:plan_mode")}
						</MenuRow>
					</MenuPanel>
				)}
				<IconButton
					label={t(accessMeta[access].label)}
					menuId="access"
					pressed={menu === "access"}
					onClick={() => toggleMenu("access")}
					className={access === "full" ? "text-[var(--warning)]" : undefined}
				>
					<DesktopIcon name={accessMeta[access].icon} size={16} />
				</IconButton>
				{menu === "access" && (
					<MenuPanel anchorId="access" side="left" className="w-64">
						{ACCESS_LEVELS.map((level) => (
							<MenuRow
								key={level}
								selected={access === level}
								icon={
									<DesktopIcon
										name={accessMeta[level].icon}
										size={14}
										className={
											level === "full" ? "text-[var(--warning)]" : undefined
										}
									/>
								}
								description={t(accessMeta[level].description)}
								onClick={() => {
									setAccess(level);
									setMenu(null);
								}}
							>
								{t(accessMeta[level].label)}
							</MenuRow>
						))}
					</MenuPanel>
				)}
				<IconButton label={t("demo:plugins")}>
					<DesktopIcon name="plug" size={16} />
				</IconButton>
				{planMode ? (
					<span className="ml-1 flex h-6 items-center gap-1 rounded-md bg-rose-400/15 pl-1.5 pr-0.5 text-[11px] text-rose-400">
						<HugeiconsIcon icon={LeftToRightListBulletIcon} size={12} />
						{t("demo:plan")}
						<button
							type="button"
							aria-label={t("demo:exit_plan_mode")}
							className="rounded p-0.5 hover:bg-rose-400/20"
							onClick={() => setPlanMode(false)}
						>
							<HugeiconsIcon icon={Cancel01Icon} size={10} />
						</button>
					</span>
				) : null}
			</div>
			<div className="flex shrink-0 items-center gap-1">
				<button
					type="button"
					aria-label={t("demo:change_model")}
					aria-expanded={menu === "model"}
					className="flex h-8 items-center gap-1.5 rounded-full bg-foreground/[0.06] px-2.5 text-xs text-foreground hover:bg-foreground/10 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary"
					onClick={() => toggleMenu("model")}
				>
					<ProviderLogo provider={activeModel.provider} size={14} />
					<span className="max-w-28 truncate font-medium">
						{activeModel.label}
					</span>
					<span className="hidden text-muted-foreground sm:inline">
						{reasoningLabel(reasoning, t)}
					</span>
					<HugeiconsIcon
						icon={ArrowDown01Icon}
						size={12}
						className="opacity-60"
					/>
				</button>
				<IconButton label={t("demo:voice_input")}>
					<DesktopIcon name="mic" size={16} />
				</IconButton>
				{sendEnabled ? (
					<DitherButton
						type="submit"
						variant="gradient"
						aria-label={t("demo:send")}
						className="size-8 shrink-0 rounded-lg border border-primary/40 text-white active:scale-95 focus-visible:ring-offset-1"
					>
						<DesktopIcon name="arrowUp" size={16} />
					</DitherButton>
				) : (
					<button
						type="submit"
						aria-label={t("demo:send")}
						disabled
						className="flex size-8 shrink-0 items-center justify-center rounded-lg bg-foreground/[0.06] text-foreground/60"
					>
						{selectedWorking ? (
							<HugeiconsIcon
								icon={Loading03Icon}
								size={14}
								className="zuse-demo-spin animate-spin"
							/>
						) : (
							<DesktopIcon name="arrowUp" size={16} />
						)}
					</button>
				)}
			</div>
			{menu === "model" ? (
				<DemoModelPicker
					activeId={modelId}
					defaultId={defaultModelId}
					favorites={favorites}
					reasoning={reasoning}
					onReasoningChange={setReasoning}
					onToggleFavorite={(id) =>
						setFavorites((current) =>
							current.includes(id)
								? current.filter((entry) => entry !== id)
								: [...current, id],
						)
					}
					onSetDefault={setDefaultModelId}
					onSelect={(next) => {
						setModelId(next.id);
						setMenu(null);
					}}
				/>
			) : null}
		</div>
	);

	const composerCard = (
		<div
			className={cn(
				"zuse-composer-glass relative z-30 rounded-[1.1rem] border shadow-[0_10px_40px_-20px_rgb(0_0_0/0.6)] transition-colors",
				planMode ? "border-rose-300/50" : "border-[var(--demo-composer-border)]",
			)}
		>
			<textarea
				ref={inputRef}
				value={prompt}
				onChange={(event) => setPrompt(event.target.value)}
				onKeyDown={(event) => {
					if (
						event.key === "Enter" &&
						!event.shiftKey &&
						!event.nativeEvent.isComposing &&
						event.nativeEvent.keyCode !== 229
					) {
						event.preventDefault();
						event.currentTarget.form?.requestSubmit();
					}
				}}
				aria-label={t("demo:message")}
				placeholder={
					selected
						? t("demo:ask_for_follow_up_changes")
						: t(
								"demo:ask_to_make_changes_at_the_mentioned_files_or_run_slash_commands_shift",
							)
				}
				className="block min-h-[4.5rem] w-full resize-none bg-transparent px-4 pt-3.5 pb-1 text-sm leading-relaxed caret-primary outline-none placeholder:text-muted-foreground/75"
			/>
			{composerBottomRow}
		</div>
	);

	return (
		<div
			data-zuse-demo
			data-theme={theme}
			className={cn(
				embedded
					? "relative h-[720px] w-full overflow-hidden bg-[var(--demo-sidebar)] text-foreground"
					: "fixed inset-0 z-[100] overflow-hidden bg-[var(--demo-sidebar)] text-foreground",
				theme === "dark" && "dark",
			)}
		>
			{embedded ? null : (
				<style>{`body:has([data-zuse-demo]) > div > nav,
				body:has([data-zuse-demo]) > div > footer { display: none !important; }`}</style>
			)}

			{/* Announces a reply starting and finishing, not its timer or text. */}
			<p className="sr-only" aria-live="polite">
				{selectedWorking ? t("demo:working") : ""}
			</p>
			<div className="flex h-full min-h-0">
				{mobileNavOpen ? (
					<button
						type="button"
						aria-label={t("demo:hide_projects_panel")}
						className="absolute inset-0 z-40 bg-black/40 md:hidden"
						onClick={() => setMobileNavOpen(false)}
					/>
				) : null}
				{sidebarOpen || mobileNavOpen ? (
					<DemoSidebar
						mobileOpen={mobileNavOpen}
						threads={threads}
						selectedId={selectedId}
						project={project}
						expandedProjects={expandedProjects}
						pinnedOpen={pinnedOpen}
						starVisible={starVisible}
						theme={theme}
						onClose={() => {
							if (mobileNavOpen) setMobileNavOpen(false);
							else setSidebarOpen(false);
						}}
						onNewThread={newThread}
						onOpenThread={openThread}
						onSelectProject={(name) => {
							selectProject(name);
							setSelectedId(null);
						}}
						onToggleProject={(name) => {
							setExpandedProjects((current) => {
								const next = new Set(current);
								if (next.has(name)) next.delete(name);
								else next.add(name);
								return next;
							});
						}}
						onTogglePinned={() => setPinnedOpen((current) => !current)}
						onDismissStar={() => setStarVisible(false)}
						onToggleTheme={toggleTheme}
					/>
				) : null}

				<div className="relative flex min-w-0 flex-1 flex-col overflow-hidden bg-[var(--demo-main)] md:my-1.5 md:mr-1.5 md:rounded-[10px] md:border md:border-[var(--demo-main-border)]">
					<div className="absolute inset-x-0 top-0 z-30 flex h-11 items-center gap-1 bg-gradient-to-b from-[var(--demo-main)] from-60% to-transparent px-2">
						<button
							type="button"
							aria-label={t("demo:show_projects_panel")}
							aria-expanded={mobileNavOpen}
							className="flex size-8 items-center justify-center rounded-md text-muted-foreground hover:bg-foreground/5 hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary md:hidden"
							onClick={() => setMobileNavOpen(true)}
						>
							<HugeiconsIcon icon={SidebarRight01Icon} size={16} />
						</button>
						{!sidebarOpen ? (
							<>
								<TrafficLights className="ml-1.5 mr-2 hidden md:flex" />
								<button
									type="button"
									aria-label={t("demo:show_projects_panel")}
									className="hidden size-8 items-center justify-center rounded-md text-muted-foreground hover:bg-foreground/5 hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary md:flex"
									onClick={() => setSidebarOpen(true)}
								>
									<HugeiconsIcon icon={SidebarRight01Icon} size={16} />
								</button>
							</>
						) : null}
						{selected ? (
							<div className="flex min-w-0 items-center gap-2 pl-2 text-[13px]">
								{selected.project ? (
									<>
										<ProjectAvatar name={selected.project} size={16} />
										<span className="shrink-0 text-muted-foreground">
											{selected.project}
										</span>
										<span className="text-muted-foreground/60">/</span>
									</>
								) : null}
								<span className="truncate font-medium">
									{threadTitle(selected, t)}
								</span>
							</div>
						) : null}
						<span className="flex-1" />
						<span
							aria-hidden
							className="hidden items-center gap-1 text-muted-foreground/80 sm:flex"
						>
							<span className="flex size-8 items-center justify-center">
								<HugeiconsIcon icon={Menu01Icon} size={16} />
							</span>
							<span className="flex size-8 items-center justify-center">
								<HugeiconsIcon icon={LayoutBottomIcon} size={16} />
							</span>
							<span className="flex size-8 items-center justify-center">
								<HugeiconsIcon icon={SidebarLeft01Icon} size={16} />
							</span>
						</span>
						<button
							type="button"
							aria-label={t(
								theme === "dark" ? "demo:light_theme" : "demo:dark_theme",
							)}
							className="flex size-8 items-center justify-center rounded-md text-muted-foreground hover:bg-foreground/5 hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary md:hidden"
							onClick={toggleTheme}
						>
							<HugeiconsIcon
								icon={theme === "dark" ? Sun03Icon : Moon02Icon}
								size={16}
							/>
						</button>
					</div>

					{selected ? (
						<div ref={shellRef} className="flex min-h-0 flex-1 flex-col">
							<DemoTranscript thread={selected} now={now} />
							<form
								onSubmit={submit}
								className="mx-auto w-full max-w-3xl px-3 pb-5 sm:px-6"
							>
								{composerCard}
							</form>
						</div>
					) : (
						<>
							<InvadersHeader className="pointer-events-none absolute inset-x-0 top-10 h-[200px] w-full text-foreground" />
							<main className="relative z-10 flex min-h-0 flex-1 flex-col items-center justify-end overflow-y-auto px-3 pt-12 pb-5 sm:px-6">
								<div
									ref={shellRef}
									className="flex h-full w-full max-w-3xl flex-col justify-end gap-4"
								>
									<div className="absolute inset-x-4 top-[40%] flex flex-col items-center gap-2 text-center">
										<ComposerHeading className="zuse-demo-heading text-balance font-medium tracking-tight text-foreground">
											{project
												? t("demo:what_should_we_build_in", { value0: project })
												: t("demo:what_should_we_build_today")}
										</ComposerHeading>
										{project ? (
											<button
												type="button"
												className="rounded text-xs text-muted-foreground transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary"
												onClick={() => {
													selectProject(null);
													inputRef.current?.focus();
												}}
											>
												{t("demo:start_without_a_project")}
											</button>
										) : null}
									</div>

									<form onSubmit={submit} className="w-full">
										<div className="relative flex flex-col">
											<NewThreadToolbar
												menu={menu}
												toggleMenu={toggleMenu}
												setMenu={setMenu}
												project={project}
												selectProject={selectProject}
												environment={environment}
												setEnvironment={setEnvironment}
												useWorktree={useWorktree}
												setUseWorktree={setUseWorktree}
												source={source}
												setSource={setSource}
												sourceTab={sourceTab}
												setSourceTab={setSourceTab}
												onImport={setPrompt}
											/>
											{composerCard}
										</div>
									</form>
									<div className="h-1" />
								</div>
							</main>
						</>
					)}
				</div>
			</div>
		</div>
	);
}

function NewThreadToolbar({
	menu,
	toggleMenu,
	setMenu,
	project,
	selectProject,
	environment,
	setEnvironment,
	useWorktree,
	setUseWorktree,
	source,
	setSource,
	sourceTab,
	setSourceTab,
	onImport,
}: {
	menu: MenuName | null;
	toggleMenu: (name: MenuName) => void;
	setMenu: (name: MenuName | null) => void;
	project: string | null;
	selectProject: (name: string | null) => void;
	environment: Environment;
	setEnvironment: (value: Environment) => void;
	useWorktree: boolean;
	setUseWorktree: (value: boolean) => void;
	source: string | null;
	setSource: (value: string | null) => void;
	sourceTab: SourceTab;
	setSourceTab: (value: SourceTab) => void;
	onImport: (text: string) => void;
}) {
	const { message: t } = useWebsiteMessages();
	return (
		<div className="zuse-attached-toolbar relative z-20 mx-auto flex min-h-9 w-[calc(100%-2.5rem)] items-center justify-between gap-2 rounded-t-[1.1rem] px-2 py-1">
			<div className="flex min-w-0 items-center gap-0.5">
				<CompactMenuButton
					menuId="project"
					label={project ?? t("demo:no_project")}
					ariaLabel={t("demo:pick_project")}
					icon={<DesktopIcon name="folder" size={14} />}
					open={menu === "project"}
					onClick={() => toggleMenu("project")}
				/>
				<CompactMenuButton
					menuId="environment"
					label={
						environment === "local" ? t("demo:this_computer") : t("demo:cloud")
					}
					ariaLabel={t("demo:choose_environment")}
					icon={
						<DesktopIcon
							name={environment === "local" ? "monitor" : "cloud"}
							size={14}
						/>
					}
					open={menu === "environment"}
					onClick={() => toggleMenu("environment")}
				/>
				<div className="hidden lg:flex">
					{project ? (
						<CompactMenuButton
							menuId="worktree"
							label={t(useWorktree ? "demo:worktree" : "demo:local")}
							ariaLabel={t("demo:worktree")}
							icon={
								<DesktopIcon
									name={useWorktree ? "branch" : "folder"}
									size={14}
								/>
							}
							open={menu === "worktree"}
							onClick={() => toggleMenu("worktree")}
						/>
					) : null}
					<CompactMenuButton
						menuId="import"
						label={t("demo:import_chat")}
						ariaLabel={t("demo:import_chat")}
						icon={<DesktopIcon name="chat" size={14} />}
						open={menu === "import"}
						onClick={() => toggleMenu("import")}
					/>
				</div>
			</div>
			{project ? (
				<div className="flex min-w-0 items-center gap-1.5">
					{source !== null ? (
						<span className="hidden min-w-0 items-center gap-1 rounded-md bg-foreground/5 py-1 pl-2 pr-1 text-[11px] text-muted-foreground sm:flex">
							<span className="max-w-40 truncate">{source}</span>
							<button
								type="button"
								aria-label={t("demo:clear_create_from_source")}
								className="rounded p-1 hover:bg-foreground/10 hover:text-foreground"
								onClick={() => setSource(null)}
							>
								<HugeiconsIcon icon={Cancel01Icon} size={12} />
							</button>
						</span>
					) : null}
					<CompactMenuButton
						menuId="source"
						label={t("demo:create_from")}
						ariaLabel={t("demo:create_from_source")}
						icon={<DesktopIcon name="pullRequest" size={14} />}
						open={menu === "source"}
						collapseOnMobile
						onClick={() => toggleMenu("source")}
					/>
				</div>
			) : null}

			{menu === "worktree" && (
				<MenuPanel anchorId="worktree" side="left" className="w-44">
					{[true, false].map((value) => (
						<MenuRow
							key={String(value)}
							selected={useWorktree === value}
							icon={
								<DesktopIcon name={value ? "branch" : "folder"} size={14} />
							}
							onClick={() => {
								setUseWorktree(value);
								setMenu(null);
							}}
						>
							{t(value ? "demo:worktree" : "demo:local")}
						</MenuRow>
					))}
				</MenuPanel>
			)}
			{menu === "import" && (
				<MenuPanel anchorId="import" side="left" className="w-72">
					{getContinueThreads(t).map((thread) => (
						<MenuRow
							key={thread.title}
							icon={<DesktopIcon name="chat" size={14} />}
							onClick={() => {
								onImport(`${thread.title}\n${thread.preview}`);
								setMenu(null);
							}}
						>
							{thread.title}
						</MenuRow>
					))}
				</MenuPanel>
			)}
			{menu === "project" ? (
				<MenuPanel
					anchorId="project"
					side="left"
					className="zuse-demo-scroll max-h-64 w-52 overflow-y-auto"
				>
					{PROJECTS.map((name) => (
						<MenuRow
							key={name}
							selected={name === project}
							icon={<ProjectAvatar name={name} size={14} />}
							onClick={() => selectProject(name)}
						>
							{name}
						</MenuRow>
					))}
					<div className="my-1 h-px bg-border" />
					<MenuRow
						icon={<HugeiconsIcon icon={Add01Icon} size={14} />}
						onClick={() => setMenu(null)}
					>
						{t("demo:add_project")}
					</MenuRow>
				</MenuPanel>
			) : null}
			{menu === "environment" ? (
				<MenuPanel anchorId="environment" side="left" className="w-60">
					<MenuRow
						selected={environment === "local"}
						icon={<DesktopIcon name="monitor" size={14} />}
						meta={t("demo:this_mac")}
						onClick={() => {
							setEnvironment("local");
							setMenu(null);
						}}
					>
						{t("demo:local_workspace")}
					</MenuRow>
					<MenuRow
						selected={environment === "cloud"}
						icon={<DesktopIcon name="cloud" size={14} />}
						meta={t("demo:live_beta")}
						onClick={() => {
							setEnvironment("cloud");
							setMenu(null);
						}}
					>
						{t("demo:cloud_workspace")}
					</MenuRow>
				</MenuPanel>
			) : null}
			{menu === "source" ? (
				<MenuPanel
					anchorId="source"
					side="right"
					className="w-[min(30rem,calc(100vw-2rem))] overflow-hidden p-0"
				>
					<div className="flex items-center gap-2 border-b border-border px-3 py-2">
						<HugeiconsIcon
							icon={Search01Icon}
							size={16}
							className="text-muted-foreground"
						/>
						<input
							aria-label={t("demo:search_create_from_sources")}
							placeholder={t("demo:search_by_title_number_or_author")}
							className="h-8 w-full bg-transparent text-sm outline-none placeholder:text-muted-foreground"
						/>
					</div>
					<div className="flex gap-1 border-b border-border px-2 py-1.5">
						{(["prs", "branches", "issues"] as const).map((tab) => (
							<button
								key={tab}
								type="button"
								className={cn(
									"min-h-9 rounded-md px-2.5 text-xs font-medium transition-colors",
									sourceTab === tab
										? "bg-foreground/[0.07] text-foreground"
										: "text-muted-foreground hover:text-foreground",
								)}
								onClick={() => setSourceTab(tab)}
							>
								{t(
									tab === "prs"
										? "demo:pull_requests"
										: tab === "branches"
											? "demo:branches"
											: "demo:issues",
								)}
							</button>
						))}
					</div>
					<div className="p-1">
						{getSourceRows(t)[sourceTab].map((row) => (
							<MenuRow
								key={row.label}
								icon={
									sourceTab === "branches" ? (
										<DesktopIcon name="branch" size={14} />
									) : sourceTab === "issues" ? (
										<HugeiconsIcon icon={FlashIcon} size={14} />
									) : (
										<DesktopIcon name="pullRequest" size={14} />
									)
								}
								meta={row.meta}
								onClick={() => {
									setSource(row.label);
									setMenu(null);
								}}
							>
								{row.label}
							</MenuRow>
						))}
					</div>
				</MenuPanel>
			) : null}
		</div>
	);
}

function DemoSidebar({
	mobileOpen,
	threads,
	selectedId,
	project,
	expandedProjects,
	pinnedOpen,
	starVisible,
	theme,
	onClose,
	onNewThread,
	onOpenThread,
	onSelectProject,
	onToggleProject,
	onTogglePinned,
	onDismissStar,
	onToggleTheme,
}: {
	/** Shown as an overlay below the md breakpoint. */
	mobileOpen: boolean;
	threads: DemoThread[];
	selectedId: string | null;
	project: string | null;
	expandedProjects: ReadonlySet<string>;
	pinnedOpen: boolean;
	starVisible: boolean;
	theme: "light" | "dark";
	onClose: () => void;
	onNewThread: () => void;
	onOpenThread: (thread: DemoThread) => void;
	onSelectProject: (name: string) => void;
	onToggleProject: (name: string) => void;
	onTogglePinned: () => void;
	onDismissStar: () => void;
	onToggleTheme: () => void;
}) {
	const { message: t } = useWebsiteMessages();
	const pinned = threads.filter((thread) => thread.pinned);
	const loose = threads.filter((thread) => !thread.project && !thread.pinned);

	return (
		<aside
			className={cn(
				"h-full min-h-0 w-[264px] shrink-0 flex-col text-foreground md:static md:z-auto md:flex md:shadow-none",
				mobileOpen
					? "absolute inset-y-0 left-0 z-50 flex bg-[var(--demo-sidebar)] shadow-2xl"
					: "hidden",
			)}
		>
			<header className="flex h-11 shrink-0 items-center gap-2 pl-3.5 pr-2">
				<TrafficLights />
				<span className="ml-1.5 flex min-w-0 items-center gap-1.5 text-[13px] font-semibold tracking-tight">
					<DesktopIcon name="logo" size={14} className="text-foreground" />
					<span className="truncate">{t("demo:zuse_beta")}</span>
				</span>
				<span className="flex-1" />
				<button
					type="button"
					aria-label={t("demo:hide_projects_panel")}
					className="flex size-7 items-center justify-center rounded-md text-muted-foreground hover:bg-foreground/5 hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary"
					onClick={onClose}
				>
					<HugeiconsIcon icon={SidebarLeft01Icon} size={15} />
				</button>
			</header>

			<nav className="flex flex-col gap-px px-2 pt-1 pb-2">
				<SidebarAction
					icon={<DesktopIcon name="chat" size={15} />}
					label={t("demo:new_thread")}
					shortcut="⌘N"
					active={selectedId === null}
					onClick={onNewThread}
				/>
				<SidebarAction
					icon={<DesktopIcon name="folder" size={15} />}
					label={t("demo:new_project")}
				/>
				<SidebarAction
					icon={<DesktopIcon name="automation" size={15} />}
					label={t("demo:automations")}
				/>
				<SidebarAction
					icon={<DesktopIcon name="plug" size={15} />}
					label={t("demo:plugins")}
				/>
				<SidebarAction
					icon={<DesktopIcon name="pullRequest" size={15} />}
					label={t("demo:pull_requests")}
				/>
			</nav>

			<div className="flex items-center gap-0.5 pl-3.5 pr-2 pt-2 pb-1 text-[12px] font-medium text-muted-foreground">
				<span className="flex-1">{t("demo:projects")}</span>
				<SidebarIconButton label={t("demo:project_actions")}>
					<HugeiconsIcon icon={MoreHorizontalIcon} size={14} />
				</SidebarIconButton>
				<SidebarIconButton label={t("demo:add_project_2")}>
					<HugeiconsIcon icon={FolderAddIcon} size={14} />
				</SidebarIconButton>
				<SidebarIconButton label={t("demo:new_project")}>
					<HugeiconsIcon icon={Add01Icon} size={14} />
				</SidebarIconButton>
			</div>

			<div className="zuse-demo-scroll min-h-0 flex-1 overflow-y-auto px-2 pb-2">
				<button
					type="button"
					aria-expanded={pinnedOpen}
					className="flex h-7 w-full items-center rounded-md px-1.5 text-left text-[11px] text-muted-foreground/80 hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary"
					onClick={onTogglePinned}
				>
					<span className="flex-1">{t("demo:pinned")}</span>
					<HugeiconsIcon
						icon={ArrowDown01Icon}
						size={12}
						className={cn("transition-transform", !pinnedOpen && "-rotate-90")}
					/>
				</button>
				{pinnedOpen ? (
					<ul className="mb-1.5 flex flex-col gap-px">
						{pinned.map((thread) => (
							<li key={thread.id}>
								<ThreadRow
									thread={thread}
									showProject
									selected={thread.id === selectedId}
									onSelect={() => onOpenThread(thread)}
								/>
							</li>
						))}
					</ul>
				) : null}

				{loose.length > 0 ? (
					<ul className="mb-1.5 flex flex-col gap-px">
						{loose.map((thread) => (
							<li key={thread.id}>
								<ThreadRow
									thread={thread}
									selected={thread.id === selectedId}
									onSelect={() => onOpenThread(thread)}
								/>
							</li>
						))}
					</ul>
				) : null}

				<ul className="flex flex-col gap-px">
					{PROJECTS.map((name) => {
						const expanded = expandedProjects.has(name);
						const projectThreads = threads.filter(
							(thread) => thread.project === name && !thread.pinned,
						);
						return (
							<li key={name}>
								<button
									type="button"
									aria-expanded={
										projectThreads.length > 0 ? expanded : undefined
									}
									className={cn(
										"flex h-8 w-full items-center gap-2 rounded-md px-1.5 text-left text-[13px] hover:bg-foreground/5 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary",
										name === project ? "text-foreground" : "text-foreground/85",
									)}
									onClick={() => {
										if (name === project) onToggleProject(name);
										else onSelectProject(name);
									}}
								>
									<ProjectAvatar
										name={name}
										size={18}
										active={name === project}
									/>
									<span className="min-w-0 flex-1 truncate font-medium">
										{name}
									</span>
									{projectThreads.length > 0 ? (
										<HugeiconsIcon
											icon={ArrowDown01Icon}
											size={12}
											className={cn(
												"text-muted-foreground transition-transform",
												!expanded && "-rotate-90",
											)}
										/>
									) : null}
								</button>
								{expanded && projectThreads.length > 0 ? (
									<ul
										aria-label={t("demo:chats", { value0: name })}
										className="mb-1 flex flex-col gap-px"
									>
										{projectThreads.map((thread) => (
											<li key={thread.id}>
												<ThreadRow
													thread={thread}
													selected={thread.id === selectedId}
													onSelect={() => onOpenThread(thread)}
												/>
											</li>
										))}
									</ul>
								) : null}
							</li>
						);
					})}
				</ul>
			</div>

			<div className="flex flex-col gap-1.5 px-2 pb-2">
				{starVisible ? (
					<div className="flex h-9 items-center gap-2 rounded-md bg-primary/15 pl-2.5 pr-1 text-[13px] font-medium text-primary">
						<a
							href={GITHUB_URL}
							target="_blank"
							rel="noreferrer"
							className="flex min-w-0 flex-1 items-center gap-2 rounded focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary"
						>
							<DesktopIcon name="star" size={15} />
							<span className="truncate">{t("demo:star_on_github")}</span>
						</a>
						<button
							type="button"
							aria-label={t("demo:dismiss")}
							className="flex size-7 items-center justify-center rounded-md hover:bg-primary/15 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary"
							onClick={onDismissStar}
						>
							<HugeiconsIcon icon={Cancel01Icon} size={12} />
						</button>
					</div>
				) : null}
				<div className="flex items-center gap-1 pl-1">
					<span className="grid size-6 shrink-0 place-items-center rounded-md bg-card ring-1 ring-border/55">
						<DitherAvatar name="Zuse workspace" size={15} hue={78} />
					</span>
					<span className="ml-1 min-w-0 flex-1 truncate text-[12px] text-muted-foreground">
						{t("demo:zuse_workspace")}
					</span>
					<SidebarIconButton label={t("demo:usage")} size="md">
						<HugeiconsIcon icon={Analytics01Icon} size={15} />
					</SidebarIconButton>
					<SidebarIconButton
						label={t(theme === "dark" ? "demo:light_theme" : "demo:dark_theme")}
						size="md"
						onClick={onToggleTheme}
					>
						<HugeiconsIcon
							icon={theme === "dark" ? Sun03Icon : Moon02Icon}
							size={15}
						/>
					</SidebarIconButton>
					<SidebarIconButton label={t("demo:settings")} size="md">
						<DesktopIcon name="gear" size={15} />
					</SidebarIconButton>
				</div>
			</div>
		</aside>
	);
}

function ThreadRow({
	thread,
	showProject = false,
	selected,
	onSelect,
}: {
	thread: DemoThread;
	showProject?: boolean;
	selected: boolean;
	onSelect: () => void;
}) {
	const { message: t } = useWebsiteMessages();
	const { status } = thread;
	return (
		<button
			type="button"
			aria-current={selected || undefined}
			className={cn(
				"flex w-full flex-col gap-0.5 rounded-md px-1.5 py-1.5 text-left focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary",
				selected ? "bg-foreground/[0.08]" : "hover:bg-foreground/5",
			)}
			onClick={onSelect}
		>
			<span className="flex w-full items-center gap-2">
				<span
					className={cn(
						"min-w-0 flex-1 truncate text-[13px]",
						status === "done" || selected
							? "font-medium text-foreground"
							: "text-foreground/90",
					)}
				>
					{threadTitle(thread, t)}
				</span>
				{status === "working" ? (
					<span className="flex shrink-0 items-center gap-1 text-[11px] text-sky-400">
						<HugeiconsIcon
							icon={Loading03Icon}
							size={12}
							className="zuse-demo-spin animate-spin"
						/>
						{t("demo:working")}
					</span>
				) : status === "done" ? (
					<HugeiconsIcon
						icon={CheckmarkCircle02Icon}
						size={14}
						aria-label={t("demo:done")}
						className="shrink-0 text-emerald-400"
					/>
				) : (
					<span className="shrink-0 text-[11px] tabular-nums text-muted-foreground">
						{status.time}
					</span>
				)}
			</span>
			<span className="flex w-full items-center gap-1.5 text-[11.5px] text-muted-foreground">
				{showProject && thread.project ? (
					<>
						<ProjectAvatar name={thread.project} size={14} />
						<span className="min-w-0 flex-1 truncate">{thread.project}</span>
					</>
				) : (
					<span className="min-w-0 flex-1 truncate">{thread.branch}</span>
				)}
				{thread.pr ? (
					<span className="flex shrink-0 items-center gap-0.5 tabular-nums">
						<DesktopIcon
							name="pullRequest"
							size={12}
							className="text-emerald-400"
						/>
						#{thread.pr}
					</span>
				) : null}
				<DesktopIcon
					name={thread.environment === "local" ? "monitor" : "cloud"}
					size={12}
					className="opacity-80"
				/>
				<ProviderLogo provider={thread.provider} size={12} />
			</span>
		</button>
	);
}

function SidebarAction({
	icon,
	label,
	shortcut,
	active = false,
	onClick,
}: {
	icon: ReactNode;
	label: string;
	shortcut?: string;
	active?: boolean;
	onClick?: () => void;
}) {
	return (
		<button
			type="button"
			onClick={onClick}
			className={cn(
				"flex h-8 w-full items-center gap-2.5 rounded-md px-1.5 text-left text-[13px] hover:bg-foreground/5 hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary",
				active ? "text-foreground" : "text-foreground/85",
			)}
		>
			<span className="shrink-0 text-muted-foreground">{icon}</span>
			<span className="min-w-0 flex-1 truncate">{label}</span>
			{shortcut ? (
				<kbd className="font-sans text-[11px] text-muted-foreground">
					{shortcut}
				</kbd>
			) : null}
		</button>
	);
}

function SidebarIconButton({
	children,
	label,
	size = "sm",
	onClick,
}: {
	children: ReactNode;
	label: string;
	size?: "sm" | "md";
	onClick?: () => void;
}) {
	return (
		<button
			type="button"
			aria-label={label}
			title={label}
			onClick={onClick}
			className={cn(
				"flex items-center justify-center rounded-md text-muted-foreground hover:bg-foreground/5 hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary",
				size === "sm" ? "size-6" : "size-8",
			)}
		>
			{children}
		</button>
	);
}
