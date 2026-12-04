'use client';

// Examples to copy, or to post straight to X with its compose window.

import { useState } from 'react';

import { SectionTitle } from './ui';

function Example({ text, what }: { text: string; what: string }) {
  const [copied, setCopied] = useState(false);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    } catch {
      setCopied(false);
    }
  };
  return (
    <li className="flex flex-col gap-3 rounded-2xl border border-line bg-surface p-4 transition hover:border-[#3a3d42] sm:flex-row sm:items-center">
      <div className="min-w-0 flex-1">
        <p className="truncate font-mono text-[15px] text-bone">{text}</p>
        <p className="mt-1 text-[13px] text-muted">{what}</p>
      </div>
      <div className="flex shrink-0 gap-2">
        <button type="button" onClick={copy} className="h-8 rounded-full border border-line px-3.5 text-[13px] font-bold text-fg transition hover:bg-white/[0.06]">
          {copied ? 'Copied' : 'Copy'}
        </button>
        <a
          href={`https://x.com/intent/post?text=${encodeURIComponent(text)}`}
          target="_blank"
          rel="noopener noreferrer"
          className="inline-flex h-8 items-center rounded-full bg-bone px-3.5 text-[13px] font-bold text-ink transition hover:bg-white"
        >
          Post on X
        </a>
      </div>
    </li>
  );
}

  const examples = [
    { text: `@${bot} close btc`, what: 'Closes your whole BTC position' },
  ];
  return (
    <section id="commands" className="scroll-mt-24">
      <SectionTitle eyebrow="Examples" title="Copy one, or post it straight to X.">
        Each one is a complete trade. Under a big account&apos;s post, reply with the same words.
      </SectionTitle>
      <ul className="grid gap-3">
        {examples.map((e) => (
          <Example key={e.text} {...e} />
        ))}
      </ul>
    </section>
  );
}
