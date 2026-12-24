// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

// The FerroTASK server the website's screens read, on loopback in CI only: the documents of
// `tests/fixtures/ferrotask/`, which the Rust suite reads as the operator API's types, with
// invented tasks a care team knows. One is overdue, so the scheduler counts one overdue timer, as
// the server does. No specification governs the stub: our own test design.

import { readFileSync } from 'node:fs';
import { createServer } from 'node:http';

/** Where the server listens; the console's `[ferrotask]` names the same address. */
const BASE = 'http://127.0.0.1:18080';

/** The operator API's root. */
const OPERATOR = '/ferrotask/operator/v1';

const fixtures = new URL('../fixtures/ferrotask/', import.meta.url);

/** The executions that need attention, the oldest first, as the console asks for them. */
const EXECUTIONS = [
    {
        uid: '4f2a91c0-6b1e-4d3a-9f7e-2c8d5b1a0e11',
        definition: 'org.example::sepsis_screening.v4.1.0',
        created_time: '2026-12-18T08:12:00Z',
        condition: 'timer_overdue',
        since: '2026-12-18T10:30:00Z',
        task: { item_id: 'draw_lactate', name: 'Draw lactate', due_time: '2026-12-18T10:30:00Z' },
    },
    {
        uid: '9b51e7d4-2c3f-4a86-b1d9-6e0f7a8b9c24',
        definition: 'org.example::pneumonia_care.v2.3.0',
        created_time: '2026-12-18T08:40:00Z',
        condition: 'proposal_pending',
        task: { item_id: 'start_antibiotics', name: 'Start antibiotics', due_time: '2026-12-18T11:15:00Z' },
    },
    {
        uid: '77c0d3b2-1a4f-4e6b-8c9d-0f2e3a4b5c62',
        definition: 'org.example::diabetic_foot_check.v2.0.0',
        created_time: '2026-12-18T09:05:00Z',
        condition: 'proposal_pending',
        task: { item_id: 'inspect_wound', name: 'Inspect the foot wound', due_time: '2026-12-18T12:00:00Z' },
    },
    {
        uid: 'a03b6e47-5d8c-4f1a-b2e3-9c0d1e2f3a73',
        definition: 'org.example::hip_surgery_recovery.v1.3.0',
        created_time: '2026-12-18T09:20:00Z',
        condition: 'proposal_pending',
        task: { item_id: 'first_walk', name: 'First walk after surgery', due_time: '2026-12-18T14:30:00Z' },
    },
].map(({ condition, since, task, ...execution }) => ({
    ...execution,
    status: 'active',
    attention: { condition, ...(since ? { since } : {}), task },
}));

type Read = Record<string, unknown>;

/** Each read the two pages make: its fixture and what the server answers in place of it. */
const answers = new Map<string, [string, (read: Read) => object]>([
    [`${OPERATOR}/daily_count`, ['daily-count.json', (read) => read]],
    [`${OPERATOR}/work_plan_execution`, ['executions-attention.json', () => ({ executions: EXECUTIONS })]],
    [`${OPERATOR}/execution_count`, ['execution-count.json', (read) => ({ ...read, attention: EXECUTIONS.length })]],
    [
        `${OPERATOR}/queue`,
        [
            'queue.json',
            (read) => ({ ...read, commit_points: { ...(read.commit_points as object), commit_pending: 0 } }),
        ],
    ],
]);

const server = createServer((request, response) => {
    const { pathname } = new URL(request.url ?? '/', BASE);
    if (pathname === '/up') {
        response.writeHead(204);
        response.end();
        return;
    }
    const answer = request.method === 'GET' ? answers.get(pathname) : undefined;
    if (!answer) {
        response.writeHead(404, { 'content-type': 'application/problem+json' });
        response.end(JSON.stringify({ type: 'about:blank', status: 404, title: 'the stub server has no such read' }));
        return;
    }
    const [fixture, change] = answer;
    const read = JSON.parse(readFileSync(new URL(fixture, fixtures), 'utf8')) as Read;
    response.writeHead(200, { 'content-type': 'application/json', 'cache-control': 'no-store' });
    response.end(JSON.stringify(change(read)));
});

server.listen(Number(new URL(BASE).port), '127.0.0.1');
