import { Button } from "@/components/button";
import { type BlogCopyLocale, blogCopy } from "@/lib/blog-copy";
export const BlogCtaSection = ({
	locale = "en",
}: {
	locale?: BlogCopyLocale;
}) => {
	const copy = blogCopy(locale);
	return (
		<section className="mx-5 flex flex-col items-start gap-6 border-y border-dotted border-border py-10 md:mx-16 md:flex-row md:items-center md:justify-between">
			<div>
				<p className="editorial-label">{copy.ctaEyebrow}</p>
				<h2 className="mt-3 text-3xl">{copy.ctaTitle}</h2>
			</div>
			<Button />
		</section>
	);
};
