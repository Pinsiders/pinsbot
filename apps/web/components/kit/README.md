The parts of the Stageshow kit the landing hero uses (MIT, see LICENSE), copied from
.claude/skills/stageshow/kit. Import from the files directly: the kit's index pulls in
Vite-only modules.
act.ts, measure.ts and stage.tsx carry @ts-nocheck: the kit is written without this
app's noUncheckedIndexedAccess. Keep them as copied; update them from the skill, not by hand.
