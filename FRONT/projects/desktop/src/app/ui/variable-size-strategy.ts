import { CdkVirtualScrollViewport, VirtualScrollStrategy } from '@angular/cdk/scrolling';
import { Injectable } from '@angular/core';
import { distinctUntilChanged, Subject } from 'rxjs';

/** Index of the item containing `offset`, by binary search over item start offsets. */
export function indexAtOffset(starts: readonly number[], offset: number): number {
  let lo = 0;
  let hi = starts.length - 1;
  if (hi < 0) return 0;
  while (lo < hi) {
    const mid = (lo + hi + 1) >> 1;
    if (starts[mid]! <= offset) lo = mid;
    else hi = mid - 1;
  }
  return lo;
}

/**
 * CDK virtual scroll strategy for rows of known, differing heights (group headers and message
 * cards). Only the rows in view (plus a buffer) are rendered, so thousands stay cheap.
 */
@Injectable()
export class VariableSizeScrollStrategy implements VirtualScrollStrategy {
  private viewport: CdkVirtualScrollViewport | null = null;
  private sizes: readonly number[] = [];
  private starts: number[] = [];
  private total = 0;
  private readonly index$ = new Subject<number>();
  readonly scrolledIndexChange = this.index$.pipe(distinctUntilChanged());

  /** Extra pixels rendered above and below the viewport. */
  private readonly buffer = 400;

  setSizes(sizes: readonly number[]): void {
    this.sizes = sizes;
    this.starts = new Array<number>(sizes.length);
    let offset = 0;
    sizes.forEach((size, i) => {
      this.starts[i] = offset;
      offset += size;
    });
    this.total = offset;
    this.update();
  }

  offsetOf(index: number): number {
    return this.starts[index] ?? 0;
  }

  attach(viewport: CdkVirtualScrollViewport): void {
    this.viewport = viewport;
    this.update();
  }

  detach(): void {
    this.index$.complete();
    this.viewport = null;
  }

  onContentScrolled(): void {
    this.update();
  }

  onDataLengthChanged(): void {
    this.update();
  }

  onContentRendered(): void {}

  onRenderedOffsetChanged(): void {}

  scrollToIndex(index: number, behavior: ScrollBehavior): void {
    this.viewport?.scrollToOffset(this.offsetOf(index), behavior);
  }

  /** Scrolls the least amount needed for the row to be fully visible. */
  ensureVisible(index: number): void {
    const viewport = this.viewport;
    if (!viewport || index < 0 || index >= this.sizes.length) return;
    const top = this.offsetOf(index);
    const bottom = top + this.sizes[index]!;
    const scrolled = viewport.measureScrollOffset();
    const height = viewport.getViewportSize();
    if (top < scrolled) viewport.scrollToOffset(top);
    else if (bottom > scrolled + height) viewport.scrollToOffset(bottom - height);
  }

  private update(): void {
    const viewport = this.viewport;
    if (!viewport) return;
    viewport.setTotalContentSize(this.total);
    const count = Math.min(viewport.getDataLength(), this.sizes.length);
    if (!count) {
      viewport.setRenderedRange({ start: 0, end: 0 });
      return;
    }
    const scrolled = viewport.measureScrollOffset();
    const height = viewport.getViewportSize();
    const start = indexAtOffset(this.starts, Math.max(0, scrolled - this.buffer));
    const end = Math.min(count, indexAtOffset(this.starts, scrolled + height + this.buffer) + 1);
    viewport.setRenderedRange({ start, end });
    viewport.setRenderedContentOffset(this.offsetOf(start));
    this.index$.next(indexAtOffset(this.starts, scrolled));
  }
}
