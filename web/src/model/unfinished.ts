// Work that lives in this page alone and would be lost were it loaded again on another server.

const under = new Set<{ why: string }>();

/** Marks work under way, `why` telling the owner what to do first; the returned function ends it. */
export function unfinished(why: string): () => void {
  const work = { why };
  under.add(work);
  return () => void under.delete(work);
}

/** The same, until `work` ends. */
export const during = <T>(why: string, work: Promise<T>): Promise<T> => work.finally(unfinished(why));

/** What the oldest work under way asks for. */
export const unfinishedWork = (): string | undefined => under.values().next().value?.why;
