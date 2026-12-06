'use client';

// One of the bot's replies, as it reads on X: several lines, one piece of data on each.

import { Avatar } from './ui';

export function ReplyExample({ bot, title, text }: { bot: string; title: string; text: string }) {
  return (
    <figure className="rounded-2xl border border-white/[0.08] bg-[rgba(20,21,26,0.5)] p-4 backdrop-blur-xl">
      <figcaption className="mb-3 text-[13px] font-semibold text-fg">{title}</figcaption>
      <div className="rounded-xl border border-line bg-ink/70 p-3">
        <div className="mb-2 flex items-center gap-2">
          <Avatar size={24} />
          <span className="text-[13px] font-bold text-fg">PINS</span>
          <span className="text-[13px] text-muted">@{bot}</span>
        </div>
        <p className="whitespace-pre-line font-mono text-[13px] leading-6 text-fg">{text}</p>
      </div>
    </figure>
  );
}
