import { useRef, type ChangeEventHandler } from "react";

export default function SourceEditor({
  value,
  onChange,
}: {
  value: string;
  onChange: ChangeEventHandler<HTMLTextAreaElement>;
}) {
  const mirror = useRef<HTMLPreElement>(null);
  return (
    <div className="source-editor">
      <pre ref={mirror} aria-hidden="true">
        {value.split("\n").map((line, i) => (
          <div key={i}>
            <span className="gutter">{i + 1}</span>
            {line
              .split(
                /(%%.*|\b(?:graph|flowchart|subgraph|end|gantt|TD|LR|BT|RL|TB)\b|-->|---|\|[^|]*\||\[[^\]]*\]|\{[^}]*\})/g,
              )
              .map((token, j) =>
                j % 2 === 0 ? (
                  token
                ) : (
                  <span
                    key={j}
                    className={
                      token.startsWith("%%")
                        ? "comment"
                        : token.startsWith("|")
                          ? "label"
                          : /^[\[{]/.test(token)
                            ? "string"
                            : "keyword"
                    }
                  >
                    {token}
                  </span>
                ),
              )}
          </div>
        ))}
      </pre>
      <textarea
        aria-label="Diagram source"
        spellCheck={false}
        wrap="off"
        value={value}
        onChange={onChange}
        onScroll={(e) =>
          mirror.current?.scrollTo(
            e.currentTarget.scrollLeft,
            e.currentTarget.scrollTop,
          )
        }
      />
    </div>
  );
}
