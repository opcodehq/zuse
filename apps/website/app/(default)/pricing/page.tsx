import { PricingView } from "@/components/pricing/pricing-view";
import { PRICING_COPY_EN } from "@/lib/copy/pricing";
import { getSEO } from "@/lib/seo";

export const metadata = getSEO({
	title: PRICING_COPY_EN.metaTitle,
	description: PRICING_COPY_EN.metaDescription,
	path: "/pricing",
});

export default function PricingPage() {
	return <PricingView copy={PRICING_COPY_EN} />;
}
