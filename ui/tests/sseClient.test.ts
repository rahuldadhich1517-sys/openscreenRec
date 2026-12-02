import { describe, it } from 'node:test';
import assert from 'node:assert/strict';
import {
  nextReconnectBackoffMs,
  parseSseChunkBuffer,
  subscribeAuthenticatedSse,
} from '../src/utils/sseClient.ts';

describe('authenticated SSE client & incremental parser', () => {
  it('parses partial chunks, CRLF boundaries, ping comments, and multiple events per chunk', () => {
    const chunk1 = ': ping\r\n\r\ndata: {"type":"trim_progress","payload":{"state":"Preparing"}}\r\n\r\ndata: {"type":"tri';
    const res1 = parseSseChunkBuffer(chunk1);
    assert.deepEqual(res1.events, ['{"type":"trim_progress","payload":{"state":"Preparing"}}']);
    assert.equal(res1.remainder, 'data: {"type":"tri');

    const chunk2 =
      res1.remainder +
      'm_progress","payload":{"state":"Encoding","progress_pct":45}}\n\ndata: {"type":"library_updated"}\n\n';
    const res2 = parseSseChunkBuffer(chunk2);
    assert.deepEqual(res2.events, [
      '{"type":"trim_progress","payload":{"state":"Encoding","progress_pct":45}}',
      '{"type":"library_updated"}',
    ]);
    assert.equal(res2.remainder, '');
  });

  it('bounds reconnect backoff delays', () => {
    assert.equal(nextReconnectBackoffMs(0), 250);
    assert.equal(nextReconnectBackoffMs(1), 500);
    assert.equal(nextReconnectBackoffMs(2), 1000);
    assert.equal(nextReconnectBackoffMs(3), 2000);
    assert.equal(nextReconnectBackoffMs(4), 4000);
    assert.equal(nextReconnectBackoffMs(20), 4000);
  });

  it('authenticates via X-OpenScreenRec-Token header without putting token in URL and rehydrates on reconnect', async () => {
    const seenUrls: string[] = [];
    const seenTokens: Array<string | undefined> = [];
    const messages: string[] = [];
    let reconnectCount = 0;
    let callIndex = 0;

    const fakeFetch: typeof fetch = async (input, init) => {
      callIndex += 1;
      const url = typeof input === 'string' ? input : input.toString();
      seenUrls.push(url);
      const hdrs = (init?.headers ?? {}) as Record<string, string>;
      seenTokens.push(hdrs['X-OpenScreenRec-Token']);

      const encoder = new TextEncoder();
      const body = new ReadableStream<Uint8Array>({
        start(controller) {
          if (callIndex === 1) {
            controller.enqueue(
              encoder.encode('data: {"type":"trim_progress","payload":{"state":"Decoding"}}\n\n')
            );
            // Force close to trigger reconnect path
            controller.close();
          } else {
            controller.enqueue(
              encoder.encode('data: {"type":"trim_progress","payload":{"state":"Completed"}}\n\n')
            );
            controller.close();
          }
        },
      });

      return new Response(body, {
        status: 200,
        headers: { 'Content-Type': 'text/event-stream' },
      });
    };

    const controller = new AbortController();
    const unsubscribe = subscribeAuthenticatedSse({
      url: '/api/events',
      authToken: 'secret-session-token-xyz',
      fetchImpl: fakeFetch,
      signal: controller.signal,
      onReconnect: () => {
        reconnectCount += 1;
      },
      onMessage: (data) => {
        messages.push(data);
        if (messages.length >= 2) {
          unsubscribe();
        }
      },
    });

    const deadline = Date.now() + 3000;
    while (messages.length < 2 && Date.now() < deadline) {
      await new Promise((r) => setTimeout(r, 25));
    }
    unsubscribe();

    assert.equal(seenUrls.every((u) => !u.includes('token=') && !u.includes('secret-session-token-xyz')), true);
    assert.deepEqual(seenTokens, ['secret-session-token-xyz', 'secret-session-token-xyz']);
    assert.equal(reconnectCount >= 1, true);
    assert.equal(messages.length, 2);
  });
});
