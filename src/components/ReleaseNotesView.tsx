import { useMemo } from "react";
import { parseReleaseNotes, type InlineSpan } from "../utils/releaseNotes";

interface ReleaseNotesViewProps {
  raw: string | null | undefined;
  emptyFallback: string;
}

function renderInlineSpans(spans: InlineSpan[]) {
  return spans.map((span, idx) => {
    if (span.kind === "strong") {
      return (
        <strong key={idx} className="font-semibold text-[var(--text-primary)]">
          {span.text}
        </strong>
      );
    }
    if (span.kind === "code") {
      return (
        <code
          key={idx}
          className="rounded-[5px] border border-[var(--border-hairline)] bg-[var(--bg-subtle)] px-1 py-0.5 font-mono text-[10.5px] num-tabular text-[var(--text-primary)]"
        >
          {span.text}
        </code>
      );
    }
    return <span key={idx}>{span.text}</span>;
  });
}

export function ReleaseNotesView({ raw, emptyFallback }: ReleaseNotesViewProps) {
  const parsed = useMemo(() => parseReleaseNotes(raw), [raw]);

  if (parsed.blocks.length === 0) {
    return (
      <div className="rounded-[8px] border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3 py-2.5 text-[12px] text-[var(--text-tertiary)]">
        {emptyFallback}
      </div>
    );
  }

  return (
    <div className="ui-release-notes max-h-56 overflow-y-auto overscroll-contain rounded-[8px] border border-[var(--border-hairline)] bg-[var(--bg-surface)] px-3.5 py-3 text-[12px] leading-[1.55] text-[var(--text-secondary)]">
      <div className="space-y-2.5">
        {parsed.blocks.map((block, idx) => {
          if (block.kind === "heading") {
            return (
              <div
                key={idx}
                className="text-[10.5px] font-semibold tracking-wide text-[var(--text-primary)] uppercase"
              >
                {block.text}
              </div>
            );
          }
          if (block.kind === "list") {
            return (
              <ul
                key={idx}
                className="space-y-1 pl-4 list-disc marker:text-[var(--text-tertiary)]"
              >
                {block.items.map((item, itemIdx) => (
                  <li key={itemIdx} className="break-words">
                    {renderInlineSpans(item)}
                  </li>
                ))}
              </ul>
            );
          }
          return (
            <p key={idx} className="break-words">
              {renderInlineSpans(block.spans)}
            </p>
          );
        })}
      </div>
    </div>
  );
}
