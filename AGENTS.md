# AIOS engineering instructions

## Mandatory AIOS engineering rule

For every problem in this five-kośa AIOS project, follow this sequence, including fixes, review findings and integration failures. Keep an entry per problem and per attempt in the stage record. Give each problem a stable ID and its owning layer.

1. **Problem** — state the observed or anticipated failure, the required invariant, and a concrete check that can disprove the proposed fix.
2. **Sanskrit guidance** — read the relevant original Sanskrit passage, cite its text and location, and explain its contextual meaning. Give an explicit analogy connecting it to this problem. Distinguish that interpretation from technical evidence.
3. **Idea** — derive a specific change from the analogy. Identify how it could fail.
4. **Solution** — choose the design, scope, responsibilities and acceptance criteria before coding. Preserve one accountable history while keeping the layers distinct.
5. **Code** — implement in the responsible layer. Keep integration changes narrow. Respect the same rule in delegated work.
6. **Check** — record actual evidence, including failures. Test the affected layer independently, its interactions and the full system. Audit, improve and retest. For 3.8c compare against the exact 3.8b baseline before advancing.
7. **Done** — only after the required checks and comparison pass. Document what remains outside the evidence.

**On failure** keep the failed evidence. Return to the original Sanskrit passage, revisit the analogy and derive the revised idea before another implementation. Count unsuccessful solution attempts per problem across sessions, branches and agents. A retry, rename or handoff never resets the count. After three unsuccessful attempts, stop that problem and dependent work. Escalate to Prabhakar before a fourth attempt with the problem, passages, analogies, three attempted remedies, results, remaining risk and the decision or help needed. Await his direction. Continue only independent work. Never weaken a check to obtain a pass.
