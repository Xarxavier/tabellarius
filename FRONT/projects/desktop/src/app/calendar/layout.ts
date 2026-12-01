import { Occurrence } from './models';

export interface Placed {
  readonly occurrence: Occurrence;
  /** Minutes from local midnight. */
  readonly top: number;
  readonly bottom: number;
  readonly column: number;
  readonly columns: number;
}

/** Minimum visual height of an event, in minutes. */
const MIN_MINUTES = 20;

/**
 * Lays out the timed occurrences of one day side by side when they overlap (classic column
 * packing per cluster of overlapping events). `span` gives each occurrence's minutes in the day.
 */
export function layoutDay(
  items: readonly { occurrence: Occurrence; top: number; bottom: number }[],
): Placed[] {
  const sorted = [...items]
    .map((i) => ({ ...i, bottom: Math.max(i.bottom, i.top + MIN_MINUTES) }))
    .sort((a, b) => a.top - b.top || b.bottom - a.bottom);
  const placed: Placed[] = [];
  let cluster: { occurrence: Occurrence; top: number; bottom: number; column: number }[] = [];
  let clusterEnd = -1;
  const columnEnds: number[] = [];

  const flush = () => {
    const columns = Math.max(1, ...cluster.map((c) => c.column + 1));
    for (const c of cluster) placed.push({ ...c, columns });
    cluster = [];
    columnEnds.length = 0;
  };

  for (const item of sorted) {
    if (item.top >= clusterEnd && cluster.length) flush();
    let column = columnEnds.findIndex((end) => end <= item.top);
    if (column < 0) column = columnEnds.length;
    columnEnds[column] = item.bottom;
    cluster.push({ ...item, column });
    clusterEnd = Math.max(clusterEnd, item.bottom);
  }
  if (cluster.length) flush();
  return placed;
}
