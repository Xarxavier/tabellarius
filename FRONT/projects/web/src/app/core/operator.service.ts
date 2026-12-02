import { HttpClient } from '@angular/common/http';
import { inject, Injectable } from '@angular/core';
import { firstValueFrom } from 'rxjs';

/** `GET /api/legal/operator`: who runs this deployment (`SITE_OPERATOR_*` on the server). */
export interface OperatorDetails {
  readonly name: string | null;
  readonly email: string | null;
  readonly address: string | null;
}

export const NO_OPERATOR_DETAILS: OperatorDetails = { name: null, email: null, address: null };

/** A plain address only: anything else is not offered as a mailto link. */
export function isPlainEmail(value: string): boolean {
  return /^[^\s@<>"'/\:]+@[^\s@<>"'/\:]+\.[^\s@<>"'/\:]+$/.test(value);
}

@Injectable({ providedIn: 'root' })
export class OperatorService {
  private readonly http = inject(HttpClient);

  /** Never fails: unknown details come back as `null` and the page shows placeholders. */
  async details(): Promise<OperatorDetails> {
    try {
      const body = await firstValueFrom(this.http.get<Partial<OperatorDetails>>('/api/legal/operator'));
      const text = (value: unknown) => (typeof value === 'string' && value.trim() ? value.trim() : null);
      return { name: text(body?.name), email: text(body?.email), address: text(body?.address) };
    } catch {
      return NO_OPERATOR_DETAILS;
    }
  }
}
