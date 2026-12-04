import type { Metadata } from "next";
import { notFound } from "next/navigation";
import { PricingView } from "@/components/pricing/pricing-view";
import { CHINESE_LOCALES, isChineseLocale } from "@/lib/chinese-locales";
import { PRICING_COPY } from "@/lib/copy/pricing";
import { getSEO } from "@/lib/seo";
import { openGraphLocale } from "@/lib/website-localization";

export const dynamicParams = false;

export function generateStaticParams() {
	return CHINESE_LOCALES.map((locale) => ({ locale }));
}

type Params = Promise<{ locale: string }>;

export async function generateMetadata({
	params,
}: {
	params: Params;
}): Promise<Metadata> {
	const { locale } = await params;
	if (!isChineseLocale(locale)) notFound();
	const copy = PRICING_COPY[locale];
	const metadata = getSEO({
		title: copy.metaTitle,
		description: copy.metaDescription,
		path: `/${locale}/pricing`,
		alternatesOf: "/pricing",
	});
	return {
		...metadata,
		openGraph: { ...metadata.openGraph, locale: openGraphLocale(locale) },
	};
}

export default async function LocalizedPricingPage({
	params,
}: {
	params: Params;
}) {
	const { locale } = await params;
	if (!isChineseLocale(locale)) notFound();
	return <PricingView copy={PRICING_COPY[locale]} path={`/${locale}/pricing`} />;
}
