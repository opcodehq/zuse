import { PRICING_PLANS } from "@/lib/pricing";
import { siteConfig } from "@/lib/seo";

/** /pricing.md: the plans on the pricing page, from the same data. */
export const pricingMarkdown = () => `# Zuse pricing

> What Zuse costs on your own computer and in the cloud. Zuse never charges for model tokens.

Web page: ${siteConfig.url}/pricing

${PRICING_PLANS.map(
	(plan) => `## ${plan.name}\n\n**${plan.price} ${plan.period}.** ${plan.summary}\n\n${plan.features.map((f) => `- ${f}`).join("\n")}\n\n${plan.offer.description}`,
).join("\n\n")}

## More detail

- [Cloud plans and billing](https://docs.zuse.sh/how-to/cloud-plans-billing)
- [Download Zuse](${siteConfig.url}/download)
`;
