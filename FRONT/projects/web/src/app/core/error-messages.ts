// Mirrors the backend `tab*` error codes (crates/tabellarius-application/src/common/errors.rs).

const messages: Record<string, string> = {
  tabBadRequest: 'The request was not valid.',
  tabUnauthorized: 'Please sign in to continue.',
  tabCsrfTokenInvalid: 'Your session could not be verified. Reload the page and try again.',
  tabNotFound: 'Not found.',
  tabUserNotFound: 'Your account could not be found. Please sign in again.',
  tabSignInUnavailable: 'Sign-in is temporarily unavailable. Please try again later.',
  tabSignInBusy: 'Many people are signing in right now. Please try again in a few minutes.',
  tabSignInStateMismatch: 'That sign-in link was not started in this browser. Please sign in again.',
  tabSignInExpired: 'The sign-in took too long or was already used. Please sign in again.',
  tabSignInDenied: 'Sign-in was cancelled.',
  tabSignInFailed: 'We could not verify your sign-in. Please try again.',
  tabDatabaseUnavailable: 'The service is temporarily unavailable.',
  tabGeneralError: 'Something went wrong. Please try again.',
  tabAdminOnly: 'This page is for administrators only.',
  tabTooManyRequests: 'Too many requests. Please wait a moment.',
  tabPayloadTooLarge: 'The request was too large.',
  tabInvalidTelemetryEvent: 'Invalid usage statistics event.',
  tabTelemetrySessionConflict: 'Invalid usage statistics session.',
};

export function errorMessage(code: string | null | undefined): string {
  return (code && messages[code]) || messages['tabGeneralError']!;
}
