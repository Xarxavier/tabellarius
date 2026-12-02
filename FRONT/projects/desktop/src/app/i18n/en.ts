import { calendarEn } from './catalog/calendar';
import { errorsEn } from './catalog/errors';
import { mailEn } from './catalog/mail';
import { shellEn } from './catalog/shell';

/** The English catalog: source of every message key. Keys are prefixed by area, so areas never collide. */
export const en = { ...shellEn, ...mailEn, ...calendarEn, ...errorsEn };

export type Messages = typeof en;
export type MessageKey = keyof Messages;
