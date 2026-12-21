// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

// The FerroTASK server the screens read, on loopback in CI only: it answers each read the console
// makes with the invented fixture under `tests/fixtures/ferrotask/`, the same documents the Rust
// suite reads as the operator API's types, so every answer is one the server could give. No
// specification governs the stub itself: our own test design.

import { readFileSync } from 'node:fs';
import { createServer } from 'node:http';

/** Where the server listens; the console's `[ferrotask]` names the same address. */
const BASE = 'http://127.0.0.1:18080';

/** The operator API's root. */
const OPERATOR = '/ferrotask/operator/v1';

const fixtures = new URL('../fixtures/ferrotask/', import.meta.url);

/** The fixture each read is answered with, by method and path. */
const answers = new Map<string, string>([
    [`GET ${OPERATOR}/execution_count`, 'execution-count.json'],
    [`GET ${OPERATOR}/work_plan_execution`, 'executions-attention.json'],
    [`GET ${OPERATOR}/queue`, 'queue.json'],
    [`GET ${OPERATOR}/acceptance_rate`, 'acceptance-rate.json'],
]);

const server = createServer((request, response) => {
    const url = new URL(request.url ?? '/', BASE);
    if (request.method === 'GET' && url.pathname === '/up') {
        response.writeHead(204);
        response.end();
        return;
    }
    const fixture = answers.get(`${request.method} ${url.pathname}`);
    if (!fixture) {
        response.writeHead(404, { 'content-type': 'application/problem+json' });
        response.end(JSON.stringify({ type: 'about:blank', status: 404, title: 'the stub server has no such read' }));
        return;
    }
    response.writeHead(200, { 'content-type': 'application/json', 'cache-control': 'no-store' });
    response.end(readFileSync(new URL(fixture, fixtures)));
});

server.listen(Number(new URL(BASE).port), '127.0.0.1');
