import { calendarEs } from './catalog/calendar';
import { errorsEs } from './catalog/errors';
import { mailEs } from './catalog/mail';
import { shellEs } from './catalog/shell';
import type { Translation } from './catalog/types';
import type { Messages } from './en';

/** The Spanish catalog (neutral, formal "usted" or impersonal wording). Same keys as `en`. */
export const es: Translation<Messages> = { ...shellEs, ...mailEs, ...calendarEs, ...errorsEs };
