export interface SseParsedResult {
  events: string[];
  remainder: string;
}

export interface AuthenticatedSseOptions {
  url?: string;
  authToken?: string;
  onMessage: (data: string) => void;
  onReconnect?: () => void;
  onConnectionState?: (connected: boolean) => void;
  fetchImpl?: typeof fetch;
  signal?: AbortSignal;
}

/**
 * Parse raw SSE UTF-8 stream text incrementally.
 * Handles `\r\n\r\n`, `\n\n`, partial chunks, multiple messages per chunk, and `: ping` comments.
 */
export function parseSseChunkBuffer(buffer: string): SseParsedResult {
  const normalized = buffer.replace(/\r\n/g, '\n');
  const parts = normalized.split('\n\n');
  const remainder = parts.pop() ?? '';
  const events: string[] = [];

  for (const frame of parts) {
    const dataLines: string[] = [];
    for (const line of frame.split('\n')) {
      if (!line || line.startsWith(':')) {
        continue;
      }
      if (line.startsWith('data:')) {
        dataLines.push(line.slice(5).replace(/^ /, ''));
      }
    }
    if (dataLines.length > 0) {
      events.push(dataLines.join('\n'));
    }
  }

  return { events, remainder };
}

export function nextReconnectBackoffMs(attempt: number): number {
  const clamped = Math.max(0, Math.min(4, attempt));
  return Math.min(4_000, 250 * 2 ** clamped);
}

/**
 * Open an authenticated `/api/events` SSE connection using `fetch()` + `X-OpenScreenRec-Token`
 * instead of placing session tokens in URL query strings.
 * Automatically reconnects with bounded exponential backoff until aborted.
 */
export function subscribeAuthenticatedSse(options: AuthenticatedSseOptions): () => void {
  const controller = new AbortController();
  const externalSignal = options.signal;
  const fetchFn = options.fetchImpl ?? fetch;
  const targetUrl = options.url ?? '/api/events';

  const onExternalAbort = () => controller.abort();
  if (externalSignal) {
    if (externalSignal.aborted) {
      controller.abort();
    } else {
      externalSignal.addEventListener('abort', onExternalAbort, { once: true });
    }
  }

  let closed = false;

  const runLoop = async () => {
    let attempt = 0;
    let hasConnectedOnce = false;

    while (!closed && !controller.signal.aborted) {
      try {
        const headers: Record<string, string> = {
          Accept: 'text/event-stream',
        };
        if (options.authToken) {
          headers['X-OpenScreenRec-Token'] = options.authToken;
        }

        const res = await fetchFn(targetUrl, {
          method: 'GET',
          headers,
          cache: 'no-store',
          signal: controller.signal,
        });

        if (!res.ok || !res.body) {
          throw new Error(`SSE HTTP ${res.status}`);
        }

        options.onConnectionState?.(true);
        if (hasConnectedOnce) {
          options.onReconnect?.();
        }
        hasConnectedOnce = true;
        attempt = 0;

        const reader = res.body.getReader();
        const decoder = new TextDecoder('utf-8');
        let buffer = '';

        while (!closed && !controller.signal.aborted) {
          const { value, done } = await reader.read();
          if (done) {
            break;
          }
          buffer += decoder.decode(value, { stream: true });
          const parsed = parseSseChunkBuffer(buffer);
          buffer = parsed.remainder;
          for (const evtData of parsed.events) {
            options.onMessage(evtData);
          }
        }

        // Flush any trailing complete frame on clean EOF
        if (buffer.trim().length > 0) {
          const flushed = parseSseChunkBuffer(`${buffer}\n\n`);
          for (const evtData of flushed.events) {
            options.onMessage(evtData);
          }
        }
      } catch (err: any) {
        if (closed || controller.signal.aborted || err?.name === 'AbortError') {
          break;
        }
      }

      options.onConnectionState?.(false);
      if (closed || controller.signal.aborted) {
        break;
      }

      const waitMs = nextReconnectBackoffMs(attempt);
      attempt += 1;
      await new Promise<void>((resolve) => {
        const timer = setTimeout(resolve, waitMs);
        controller.signal.addEventListener(
          'abort',
          () => {
            clearTimeout(timer);
            resolve();
          },
          { once: true }
        );
      });
    }
  };

  void runLoop();

  return () => {
    closed = true;
    controller.abort();
    if (externalSignal) {
      externalSignal.removeEventListener('abort', onExternalAbort);
    }
  };
}
