// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

import type { PageSize } from '@ferrohealth/ui';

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
export type Attention = {
    condition: string;
    since: string | null;
    refusal: string | null;
    task: string | null;
    due: string | null;
};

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

/** A tab of the executions list (`views::executions::Tab`). */
export type Tab = 'attention' | 'active' | 'ended' | 'all';

/** The executions list (`views::executions::Listing`). */
export type Listing = {
    tab: Tab;
    counts: Part<Counts>;
    page: Part<{ executions: Execution[]; next: string | null }>;
    trail: string[];
    order: { key: 'created' | 'status'; descending: boolean };
    statuses: string[];
    size: PageSize;
};

/** What the banner of an execution's page names (`views::execution::Alarm`). */
export type Alarm =
    | { kind: 'executionFailed' }
    | { kind: 'overdue'; item: string; number: number; state: string; due: string; started: string | null }
    | { kind: 'failed'; item: string; number: number; ended: string | null }
    | { kind: 'documentWaits'; item: string | null; number: number | null };

/** One plan execution (`views::execution::PlanRecord`). */
export type PlanRecord = {
    uid: string;
    planId: string;
    number: number;
    status: string;
    start: string | null;
    end: string | null;
    items: number;
};

/** One group or task execution (`views::execution::ItemRecord`). */
export type ItemRecord = {
    uid: string;
    kind: 'task' | 'group';
    itemId: string;
    plan: string;
    number: number;
    iteration: number | null;
    state: string;
    available: string | null;
    earliest: string | null;
    due: string | null;
    start: string | null;
    end: string | null;
    priority: string | null;
    branch: string | null;
    added: string[];
    overdue: boolean;
    documentWaits: boolean;
};

/** One proposal (`views::execution::Proposed`). */
export type Proposed = {
    uid: string;
    kind: string;
    target: string;
    transition: string | null;
    state: string;
    created: string;
    decided: string | null;
};

/** One hold (`views::execution::Held`). */
export type Held = {
    uid: string;
    target: string;
    cause: string;
    outcome: string;
    state: string;
    until: string | null;
    created: string;
    ended: string | null;
};

/** One work plan execution with its records (`views::execution::Execution`). */
export type ExecutionRecord = {
    uid: string;
    definition: string;
    status: string;
    created: string;
    activated: string | null;
    origin: string | null;
    ended: string | null;
    replaces: string | null;
    replacedBy: string | null;
    alarms: Alarm[];
    plans: PlanRecord[];
    items: ItemRecord[];
    proposals: Proposed[];
    holds: Held[];
};

/** One event of an execution's history (`views::execution::Event`). */
export type HistoryEvent = {
    sequence: number;
    class: string;
    verb: string | null;
    time: string | null;
    target: string | null;
    state: string | null;
    source: string | null;
    erased: boolean;
};

/** A page of an execution's events (`views::execution::Events`). */
export type Events = { rows: HistoryEvent[]; page: number; size: number; more: boolean };

/** An execution's page (`views::execution::Page`). */
export type ExecutionPage = { execution: Part<ExecutionRecord>; history: Part<Events> };

/** A records tab of an execution (`views::execution::RecordsTab`). */
export type RecordsTab = 'items' | 'plans' | 'proposals' | 'holds';

/** One commit point that waits (`views::queues::Point`). */
export type Point = {
    id: string;
    execution: string | null;
    /** The decision record it came from, `null` for a point of a plan. */
    decision: string | null;
    template: string;
    attempts: number;
    cdrStatus: number | null;
    refusal: string | null;
    request: string | null;
    next: string | null;
};

/** The lanes and the scheduler (`views::queues::Report`). */
export type Report = {
    measured: string;
    queues: Queues;
    nextAttempt: string | null;
    firing: number;
    dispatchHeld: number;
    cancellationsOwed: number;
};

/** The Queues page (`views::queues::Page`). */
export type QueuesPage = { tab: 'commit_pending' | 'held'; report: Part<Report>; points: Part<Point[]> };

/** A lifecycle state of the drafts' "Versioning" (`ferrotask_operator_api::lifecycle::LifecycleState`). */
export type LifecycleState = 'development' | 'release_candidate' | 'published' | 'deprecated' | 'rejected';

/** A tab of the definitions lists (`views::definitions::Tab`). */
export type DefinitionTab = 'all' | 'workPlans' | 'modules' | 'taskDefinitions';

/** One artefact as a definitions list shows it (`views::definitions::Definition`). */
export type Definition = {
    hash: string;
    id: string;
    kind: 'workPlan' | 'taskDefinition' | 'module' | null;
    version: string;
    lifecycle: LifecycleState | null;
    approval: 'draft' | 'approved' | 'retired';
    authors: string[];
    uploaded: string;
};

/** A definitions list (`views::definitions::Listing`). */
export type DefinitionListing = {
    tab: DefinitionTab;
    lifecycle: LifecycleState | null;
    order: { key: 'uploaded' | 'definition' | 'kind'; descending: boolean };
    page: number;
    size: PageSize;
    listed: Part<{ definitions: Definition[]; more: boolean }>;
};

/** A tab of a definition's page (`views::definition::PageTab`). */
export type DefinitionPageTab = 'overview' | 'approvals' | 'automation' | 'history';

/** The one move a version's state allows next (`views::definition::NextStep`). */
export type NextStep = 'releaseCandidate' | 'sign' | 'approve' | 'deploy' | 'deprecated' | 'rejected' | 'retired';

/** A definition's heading (`views::definition::Heading`). */
export type DefinitionHeading = {
    definition: Definition;
    name: string;
    purpose: string | null;
    misuse: string | null;
    /** The parts of a work plan the server does not start by itself, by class. */
    notStarted: { class: string; count: number }[];
    next: NextStep;
};

/** One approval record (`views::definition::Record`). */
export type ApprovalRow = {
    uid: string;
    kind: 'approval' | 'retirement' | 'grant' | 'withdrawal';
    inForce: boolean;
    approver: string;
    role: string | null;
    covers: string[];
    at: string;
};

/** How the automation policy handles an output or dispatch (`ferrotask_operator_api::artefact::Handled`). */
export type Handled = {
    path: string;
    output?: string;
    class?: string;
    operation?: string;
    handling: 'attended' | 'manual' | 'logistics' | 'proposal' | 'grantable';
};

/** One engine move (`views::definition::MoveRow`). */
export type MoveRow = {
    item: string | null;
    path: string;
    kind: 'start' | 'exit' | 'choice' | 'repeat' | 'dispatch' | 'priority';
    confirmation: string | null;
    personConfirms: boolean;
    authorisationLifts: boolean;
};

/** The Automation tab's load report (`views::definition::Automation`). */
export type Automation = {
    moves: MoveRow[];
    outputs: Handled[];
    dispatches: Handled[];
    grantable: string[];
    refusals: string[];
};

/** The body of a definition's page by its tab (`views::definition::Body`). */
export type DefinitionBody =
    | { tab: 'overview'; usedBy: Part<Definition[]> | null }
    | { tab: 'approvals'; records: Part<ApprovalRow[]> }
    | { tab: 'automation'; report: Part<Automation>; grants: Part<ApprovalRow[]> }
    | { tab: 'history'; versions: Part<Definition[]>; records: Part<ApprovalRow[]> };

/** A definition's page (`views::definition::Page`). */
export type DefinitionPage = {
    tab: DefinitionPageTab;
    definition: Part<DefinitionHeading>;
    body: DefinitionBody | null;
};
