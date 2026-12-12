type SummaryBlock =
  | { kind: "List"; items: string[] }
  | { kind: "KeyValue"; pairs: { key: string; value: string }[] }
  | { kind: "BarChart"; title: string; points: { label: string; value: number }[]; unit: string };

export function summaryBlock(spec: string): SummaryBlock | null {
  if (spec.length > 64000) return null;
  const match = /^\s*root\s*=\s*(List|KeyValue|BarChart)\s*\((.*)\)\s*$/.exec(spec);
  if (!match) return null;
  const args = match[2]!.replace(/"(?:[^"\\]|\\.)*"|\b(key|value|label)\s*:/g,
    (token, key) => key ? '"' + key + '":' : token);
  try {
    const values: unknown[] = JSON.parse("[" + args + "]");
    const [first, points, unit = ""] = values;
    if (values.length === 1 && Array.isArray(first) && first.length > 0 && first.length <= 100) {
      if (match[1] === "List" && first.every(item => typeof item === "string")) return { kind: "List", items: first };
      if (match[1] === "KeyValue" && first.every(item => typeof item?.key === "string" && typeof item.value === "string" && Object.keys(item).length === 2)) {
        return { kind: "KeyValue", pairs: first };
      }
    }
    if (match[1] === "BarChart" && values.length <= 3 && typeof first === "string" && typeof unit === "string"
      && Array.isArray(points) && points.length > 0 && points.length <= 100
      && points.every(p => typeof p?.label === "string" && Number.isFinite(p.value) && p.value >= 0 && Object.keys(p).length === 2)) {
      return { kind: "BarChart", title: first, points, unit };
    }
  } catch {
    return null;
  }
  return null;
}
