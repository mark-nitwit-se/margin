/** What a failed request says about the connection. Pure functions. */

/** The error in the body of an answer, if the body is one of a Margin server: `{ "error": "…" }`. */
export function errorText(body: string): string | null {
  try {
    const { error } = JSON.parse(body);
    return typeof error === 'string' ? error : null;
  } catch {
    return null;
  }
}

/**
 * True if an answer comes from something in front of a server that does not answer, such as a proxy, so it is the same as no
 * answer. Margin gives JSON with every error, and never 502, 504 or the 520 to 530 of Cloudflare. It does give 503 itself, when
 * its database is busy: that is an answer, and its text says what to do. A 401, 403, 407 or 429 that is not from Margin is the
 * login or the challenge of a proxy. Above all, it must not end the session. A 404 that is not from Margin is one of a proxy that
 * does not know where the server is at the moment. It must not count as a document that was deleted, or a change that waits is lost.
 */
export function isNoAnswer(status: number, error: string | null): boolean {
  if (status === 502 || status === 504 || (status >= 520 && status <= 530)) return true;
  return error === null && (status >= 500 || [401, 403, 404, 407, 429].includes(status));
}
