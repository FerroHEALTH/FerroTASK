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

/** One artefact of `definitions.json`, as `GET /definition` lists it. */
type Listed = { kind: string; declared_id: string; lifecycle_state?: string };

/**
 * `GET /definition` over `definitions.json`, narrowed by `kind`, `class` and `lifecycle_state`
 * and paged by `offset` and `fetch`, as the server narrows its store.
 */
function definitions(url: URL): string {
    const all = JSON.parse(readFileSync(new URL('definitions.json', fixtures), 'utf8')) as Listed[];
    const kind = url.searchParams.get('kind');
    const definitionClass = url.searchParams.get('class');
    const state = url.searchParams.get('lifecycle_state');
    const offset = Number(url.searchParams.get('offset') ?? '0');
    const fetch = Number(url.searchParams.get('fetch') ?? '25');
    const kept = all.filter(
        (artefact) =>
            (!kind || artefact.kind === kind) &&
            (!definitionClass || artefact.declared_id.includes(`::openEHR-PROC-${definitionClass}.`)) &&
            (!state || artefact.lifecycle_state === state),
    );
    return JSON.stringify(kept.slice(offset, offset + fetch));
}

/** The fixture each read is answered with, by method and path. */
const answers = new Map<string, string>([
    [`GET ${OPERATOR}/execution_count`, 'execution-count.json'],
    [`GET ${OPERATOR}/work_plan_execution`, 'executions-attention.json'],
    [`GET ${OPERATOR}/queue`, 'queue.json'],
    [`GET ${OPERATOR}/daily_count`, 'daily-count.json'],
]);

/** The fixture of a read whose address names a record or a state, `undefined` for any other. */
function matched(method: string, url: URL): string | undefined {
    if (method !== 'GET') return undefined;
    const execution = /^\/ferrotask\/operator\/v1\/work_plan_execution\/[0-9a-f-]{36}(\/history)?$/.exec(url.pathname);
    if (execution) return execution[1] ? 'history.json' : 'execution.json';
    if (url.pathname === `${OPERATOR}/commit_point`) {
        return url.searchParams.get('state') === 'held' ? 'commit-points-held.json' : 'commit-points.json';
    }
    return undefined;
}

const server = createServer((request, response) => {
    const url = new URL(request.url ?? '/', BASE);
    if (
        request.method === 'POST' &&
        /^\/ferrotask\/rest\/openehr\/v1\/pending_commit\/[0-9a-f-]{36}\/retry$/.test(url.pathname)
    ) {
        response.writeHead(204);
        response.end();
        return;
    }
    if (request.method === 'GET' && url.pathname === '/ferrotask/rest/openehr/v1/definition') {
        response.writeHead(200, { 'content-type': 'application/json', 'cache-control': 'no-store' });
        response.end(definitions(url));
        return;
    }
    if (request.method === 'GET' && url.pathname === '/up') {
        response.writeHead(204);
        response.end();
        return;
    }
    const fixture = answers.get(`${request.method} ${url.pathname}`) ?? matched(request.method ?? '', url);
    if (!fixture) {
        response.writeHead(404, { 'content-type': 'application/problem+json' });
        response.end(JSON.stringify({ type: 'about:blank', status: 404, title: 'the stub server has no such read' }));
        return;
    }
    response.writeHead(200, { 'content-type': 'application/json', 'cache-control': 'no-store' });
    response.end(readFileSync(new URL(fixture, fixtures)));
});

server.listen(Number(new URL(BASE).port), '127.0.0.1');
