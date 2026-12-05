import { getSEO } from "@/lib/seo";
import { GuidedReviewDemo } from "@/components/demo/guided-review/guided-review-demo";

export const metadata = getSEO({
	absoluteTitle: "Guided review demo — Zuse",
	description:
		"Walk through a real Zuse pull request the way Zuse shows it: an overview, a guide in reading order beside the code, and the full diff.",
	path: "/demo/guided-review",
});

export default function GuidedReviewDemoPage() {
	return (
		<>
			<h1 className="sr-only">Guided review demo</h1>
			<GuidedReviewDemo />
		</>
	);
}
