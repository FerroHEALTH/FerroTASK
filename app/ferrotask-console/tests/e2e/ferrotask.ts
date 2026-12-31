// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

// The FerroTASK server the screens read, on loopback in CI only: it answers each read the console
// makes with the invented fixture under `tests/fixtures/ferrotask/`, the same documents the Rust
// suite reads as the operator API's types, so every answer is one the server could give. No
// specification governs the stub itself: our own test design.

import { readFileSync } from 'node:fs';
import { createServer } from 'node:http';

import { serves } from '../served/served.ts';

/** Where the server listens; the console's `[ferrotask]` names the same address. */
const BASE = 'http://127.0.0.1:18080';

/** The operator API's root. */
const OPERATOR = '/ferrotask/operator/v1';

const fixtures = new URL('../fixtures/ferrotask/', import.meta.url);

/** One artefact of `definitions.json`, as `GET /definition` lists it. */
type Listed = { kind: string; declared_id: string; version_label: string; lifecycle_state?: string };

/** The namespace and concept of an artefact's identifier, as the server stores them. */
function identity(artefact: Listed): [string, string] {
    const [namespace = '', rest = ''] = artefact.declared_id.split('::');
    const concept = rest.replace(/^openEHR-PROC-[A-Z_]+\./, '').replace(`.v${artefact.version_label}`, '');
    return [namespace, concept];
}

/** The fixtures of each artefact a definition's page reads, by its identifier. */
const DESCRIBED = new Map<string, string>([
    ['org.example.ward::openEHR-PROC-WORK_PLAN.sepsis_screening.v4.2.0-rc.1', 'sepsis_screening'],
    ['org.example.ward::qsofa.v2.0.0', 'qsofa'],
    ['org.example.ward::openEHR-PROC-TASK_DEFINITION.venous_blood.v1.0.0', 'venous_blood'],
]);

/**
 * `GET /definition` over `definitions.json`, narrowed by `kind`, `class` and `lifecycle_state`,
 * `namespace` and `concept`, and paged by `offset` and `fetch`, as the server narrows its store.
 * A `dependency` stands in for the store's dependency index with the published work plans.
 */
function definitions(url: URL): string {
    const all = JSON.parse(readFileSync(new URL('definitions.json', fixtures), 'utf8')) as Listed[];
    const kind = url.searchParams.get('kind');
    const definitionClass = url.searchParams.get('class');
    const state = url.searchParams.get('lifecycle_state');
    const namespace = url.searchParams.get('namespace');
    const concept = url.searchParams.get('concept');
    const dependency = url.searchParams.get('dependency');
    const offset = Number(url.searchParams.get('offset') ?? '0');
    const fetch = Number(url.searchParams.get('fetch') ?? '25');
    const kept = all.filter(
        (artefact) =>
            (!kind || artefact.kind === kind) &&
            (!definitionClass || artefact.declared_id.includes(`::openEHR-PROC-${definitionClass}.`)) &&
            (!state || artefact.lifecycle_state === state) &&
            (!namespace || identity(artefact)[0] === namespace) &&
            (!concept || identity(artefact)[1] === concept) &&
            (!dependency ||
                (artefact.declared_id.includes('::openEHR-PROC-WORK_PLAN.') &&
                    artefact.lifecycle_state === 'published')),
    );
    return JSON.stringify(kept.slice(offset, offset + fetch));
}

/** The fixture each read is answered with, by method and path. */
const answers = new Map<string, string>([
    [`GET ${OPERATOR}/execution_count`, 'execution-count.json'],
    [`GET ${OPERATOR}/work_plan_execution`, 'executions-attention.json'],
    [`GET ${OPERATOR}/daily_count`, 'daily-count.json'],
]);

/** The fixture of a read whose address names a record or a state, `undefined` for any other. */
function matched(method: string, url: URL): string | undefined {
    if (method !== 'GET') return undefined;
    const execution = /^\/ferrotask\/operator\/v1\/work_plan_execution\/[0-9a-f-]{36}(\/history)?$/.exec(url.pathname);
    if (execution) return execution[1] ? 'history.json' : 'execution.json';
    const definition = /^\/ferrotask\/rest\/openehr\/v1\/definition\/([^/]+)(\/approval)?$/.exec(url.pathname);
    const described = DESCRIBED.get(decodeURIComponent(definition?.[1] ?? ''));
    if (definition && described) {
        if (definition[2]) return `approvals-${described}.json`;
        return url.searchParams.get('view') === 'load_report'
            ? `load-report-${described}.json`
            : `definition-${described}.json`;
    }
    if (url.pathname === `${OPERATOR}/commit_point`) {
        return 'commit-points.json';
    }
    return undefined;
}

/** The held points of `commit-points-held-three.json`. */
const HELD = (
    JSON.parse(readFileSync(new URL('commit-points-held-three.json', fixtures), 'utf8')) as {
        commit_points: { commit_id: string }[];
    }
).commit_points;

/** The points no longer held: every one until a journey asks for them, then those it decided. */
const decided = new Set(HELD.map((point) => point.commit_id));

/** The held points no journey has decided yet. */
function held(): { commit_id: string }[] {
    return HELD.filter((point) => !decided.has(point.commit_id));
}

/** `GET /queue`: the fixture with the count of the points still held. */
function queue(): string {
    const report = JSON.parse(readFileSync(new URL('queue.json', fixtures), 'utf8')) as {
        commit_points: { held: number };
    };
    report.commit_points.held = held().length;
    return JSON.stringify(report);
}

const server = createServer((request, response) => {
    const url = new URL(request.url ?? '/', BASE);
    if (url.pathname !== '/up' && url.pathname !== '/decided' && !serves(request.method ?? 'GET', url.pathname)) {
        console.error(`FerroTASK serves no ${request.method} ${url.pathname}`);
        response.writeHead(500, { 'content-type': 'application/problem+json' });
        response.end(JSON.stringify({ type: 'about:blank', status: 500, title: 'FerroTASK serves no such route' }));
        return;
    }
    if (
        request.method === 'POST' &&
        /^\/ferrotask\/rest\/openehr\/v1\/pending_commit\/[0-9a-f-]{36}\/retry$/.test(url.pathname)
    ) {
        response.writeHead(204);
        response.end();
        return;
    }
    // Not a route of the server: a journey starts with every point held again.
    if (request.method === 'DELETE' && url.pathname === '/decided') {
        decided.clear();
        response.writeHead(204);
        response.end();
        return;
    }
    const decision = /^\/ferrotask\/rest\/openehr\/v1\/held_commit\/([0-9a-f-]{36})\/decision$/.exec(url.pathname);
    if (request.method === 'POST' && decision?.[1]) {
        decided.add(decision[1]);
        response.writeHead(200, { 'content-type': 'application/json', 'cache-control': 'no-store' });
        response.end(JSON.stringify({ decided: 'released' }));
        return;
    }
    if (
        request.method === 'GET' &&
        url.pathname === `${OPERATOR}/commit_point` &&
        url.searchParams.get('state') === 'held'
    ) {
        response.writeHead(200, { 'content-type': 'application/json', 'cache-control': 'no-store' });
        response.end(JSON.stringify({ commit_points: held() }));
        return;
    }
    if (request.method === 'GET' && url.pathname === `${OPERATOR}/queue`) {
        response.writeHead(200, { 'content-type': 'application/json', 'cache-control': 'no-store' });
        response.end(queue());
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
