"use client";
import {
	useWebsiteMessages,
	type WebsiteMessage,
	WebsiteRichMessage,
} from "@zuse/i18n/website/react";
import Link from "next/link";
import React from "react";
import { Container } from "@/components/container";
import { Header } from "@/components/header";
import {
	Accordion,
	AccordionContent,
	AccordionItem,
	AccordionTrigger,
} from "@/components/ui/accordion";
import { FAQ_ITEMS } from "@/lib/faq-items";
import { DOCS_START_URL, DOWNLOAD_URL, GITHUB_URL } from "@/lib/site";

const getData = (t: WebsiteMessage) =>
	FAQ_ITEMS.map((item) => ({
		question: t(item.question),
		answer: t(item.answer),
	}));

export const FAQ = () => {
	const { message: t } = useWebsiteMessages();

	return (
		<section id="faq" className="w-full scroll-mt-24">
			<Container className="grid grid-cols-1 gap-15 py-20 md:py-30 lg:grid-cols-2">
				<div className="flex flex-col gap-4 pt-8">
					<Header>{t("faq:heading")}</Header>
					<div className="landing-prose text-muted-foreground text-base">
						<WebsiteRichMessage
							id="faq:intro_download_docs_github"
							values={{}}
							components={{
								part0: (
									<a
										href={DOWNLOAD_URL}
										className="text-primary underline underline-offset-3"
									/>
								),
								part1: (
									<Link
										href={DOCS_START_URL}
										className="text-primary underline underline-offset-3"
									/>
								),
								part2: (
									<Link
										href={GITHUB_URL}
										target="_blank"
										rel="noopener noreferrer"
										className="text-primary underline underline-offset-3"
									/>
								),
							}}
						/>
					</div>
				</div>
				<div className="h-full w-full">
					<Accordion defaultValue={[getData(t)[0].question]}>
						{getData(t).map((item, index) => (
							<React.Fragment key={item.question}>
								<AccordionItem value={item.question} className="py-4">
									<AccordionTrigger className="-tracking-xs text-foreground text-base leading-6 font-medium">
										{item.question}
									</AccordionTrigger>
									<AccordionContent className="landing-prose text-muted-foreground">
										{item.answer}
									</AccordionContent>
								</AccordionItem>
								{getData(t).length - 1 !== index && (
									<div className="bg-white/10 h-px w-full" />
								)}
							</React.Fragment>
						))}
					</Accordion>
				</div>
			</Container>
		</section>
	);
};
