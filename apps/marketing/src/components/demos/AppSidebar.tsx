import { Spinner } from "@/components/stageshow/kit/parts/Spinner";
import { Brand, type BrandName } from "./brands";
import { AppIcon } from "./zuse-ui";

// The desktop app's sidebar, for the feature scenes: New thread, the project
// and its threads, each with a status line and the agent working on it.

export type SidebarThread = {
	title: string;
	agent: BrandName;
	status: "working" | "ready" | "pr" | "limit" | "idle";
	meta?: string;
	active?: boolean;
};

const STATUS_LABEL: Record<SidebarThread["status"], string> = {
	working: "Working",
	ready: "Ready",
	pr: "",
	limit: "Limit reached",
	idle: "",
};

export function AppSidebar({ project = "zuse-app", threads }: { project?: string; threads: SidebarThread[] }) {
	return (
		<div className="zs">
			<div className="zs-nav">
				<span className="zs-nav-row">
					<AppIcon name="chat" size={12} />
					New thread
					<kbd>⌘N</kbd>
				</span>
				<span className="zs-nav-row">
					<AppIcon name="automation" size={12} />
					Automations
				</span>
				<span className="zs-nav-row">
					<AppIcon name="pullRequest" size={12} />
					Pull requests
				</span>
			</div>
			<div className="zs-section">Projects</div>
			<div className="zs-project">
				<span className="zs-project-mark">{project[0].toUpperCase()}</span>
				{project}
			</div>
			{threads.map((t) => (
				<div key={t.title} className="zs-thread" data-active={t.active || undefined}>
					<span className="zs-thread-title">{t.title}</span>
					<span className="zs-thread-meta">
						<span className="zs-status" data-status={t.status}>
							{t.status === "working" && <Spinner size={9} />}
							{t.status === "ready" && (
								<svg viewBox="0 0 16 16" width="9" height="9" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
									<path d="m3.5 8.5 3 3 6-7" />
								</svg>
							)}
							{t.status === "pr" && <AppIcon name="pullRequest" size={9} />}
							{t.status === "pr" ? t.meta : STATUS_LABEL[t.status] || t.meta}
						</span>
						<Brand name={t.agent} size={10} />
					</span>
				</div>
			))}
		</div>
	);
}
