const LINK = /^https:\/\/(?:linear\.app\/\S+\/issue\/|[a-z0-9-]+\.atlassian\.net\/\S*)[A-Za-z][A-Za-z0-9_]*-\d+\S*$/;
const KEY = /^[A-Z][A-Z0-9_]*-\d{1,9}$/;
/** Whether a paste is only a Linear or Jira issue link, or an issue key. The engine decides whether the issue exists. */
export const namesIssue = (text: string) => LINK.test(text.trim()) || KEY.test(text.trim());
