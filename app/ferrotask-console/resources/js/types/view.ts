// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

/** How a read of FerroTASK failed (`ferrotask::Failure`). */
export type Failure = {
    kind: 'forbidden' | 'refused' | 'unreachable' | 'unreadable';
    status: number | null;
    code: string | null;
};

/** One part of a page, read on its own (`views::part::Part`). */
export type Part<T> = { state: 'read'; value: T } | { state: 'failed'; failure: Failure };

/** The executions by state (`views::overview::Counts`). */
export type Counts = {
    active: number;
    attention: number;
    ended: number;
    openTasks: number;
    unclaimedTasks: number;
};

/** What an execution needs attention for (`views::overview::Attention`). */
export type Attention = { condition: string; since: string | null; task: string | null; due: string | null };

/** One execution as a list shows it (`views::overview::Execution`). */
export type Execution = {
    uid: string;
    definition: string;
    status: string;
    created: string;
    attention: Attention | null;
};

/** The lanes' queues (`views::overview::Queues`). */
export type Queues = {
    intent: number;
    commitPending: number;
    held: number;
    dispatchDue: number;
    dispatchOpen: number;
    deliveriesFailing: number;
    journalUnpublished: number;
    timersArmed: number;
    timersOverdue: number;
    oldestOverdue: string | null;
};

/** What happened on one day (`views::overview::Day`). */
export type Day = { date: string; started: number; committed: number; cards: number; accepted: number };
