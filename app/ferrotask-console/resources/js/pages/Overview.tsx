// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

import {
    buttonVariants,
    DefinitionList,
    OverviewPage,
    StatusBadge,
    useFormat,
    type AttentionItem,
    type OverviewStats,
} from '@ferrohealth/ui';
import { Head, router } from '@inertiajs/react';
import { RefreshCwIcon } from 'lucide-react';

import { FailureNote } from '@/components/FailureNote';
import { useConsoleMessages } from '@/lang';
import { concept } from '@/lib/definition';
import { fill } from '@/lib/format';
import type { FrameProps } from '@/types/global';
import type { Counts, Day, Execution, Failure, Part, Queues } from '@/types/view';

/** The Overview's props (`views::overview::Overview`). */
type Props = {
    overview: {
        counts: Part<Counts>;
        attention: Part<Execution[]>;
        queues: Part<Queues>;
        days: Part<Day[]>;
        period: number;
    };
};

/** The periods the chart offers, in days (`handlers::overview::PERIODS`). */
const PERIODS = [7, 30, 90] as const;

/** The conditions that stop work, drawn in the destructive tone; the rest wait. */
const STOPPING = new Set(['commit_held', 'task_failed']);

/** A day as an instant at its noon in UTC, so no reader's zone moves it to another date. */
const noon = (date: string) => `${date}T12:00:00Z`;

/** What needs the operator, the executions running and their open tasks, today's cards, executions started per day and the lanes' health. */
export default function Overview({ overview }: Readonly<Props>) {
    const t = useConsoleMessages();
    const o = t.overview;
    const { number, moment, dayMonth, shortTime } = useFormat();
    const counts = overview.counts.state === 'read' ? overview.counts.value : null;
    const queues = overview.queues.state === 'read' ? overview.queues.value : null;
    const days = overview.days.state === 'read' ? overview.days.value : [];
    const executions = overview.attention.state === 'read' ? overview.attention.value : [];
    const today = days.at(-1);

    const failed = (part: string, failure: Failure): AttentionItem => ({
        id: `failed-${part}`,
        title: fill(o.readFailed, { part }),
        meta: t.failure[failure.kind] ?? undefined,
        tone: 'bad',
        state: o.failed,
        href: '/',
    });
    const parts = [
        ['counts', overview.counts],
        ['attention', overview.attention],
        ['queues', overview.queues],
        ['days', overview.days],
    ] as const;
    const lanes: AttentionItem[] = queues
        ? [
              ...(queues.held > 0
                  ? [
                        {
                            id: 'held',
                            title: fill(o.heldCommits, { count: number(queues.held) }),
                            meta: o.heldCommitsMeta,
                            tone: 'bad' as const,
                            state: o.held,
                            href: '/',
                        },
                    ]
                  : []),
              ...(queues.timersOverdue > 0
                  ? [
                        {
                            id: 'timers',
                            title: fill(o.overdueTimers, { count: number(queues.timersOverdue) }),
                            meta: queues.oldestOverdue
                                ? fill(o.overdueTimersMeta, { when: moment(queues.oldestOverdue) })
                                : undefined,
                            tone: 'warn' as const,
                            state: o.behind,
                            href: '/',
                        },
                    ]
                  : []),
              ...(queues.deliveriesFailing > 0
                  ? [
                        {
                            id: 'deliveries',
                            title: fill(o.failingDeliveries, { count: number(queues.deliveriesFailing) }),
                            meta: o.failingDeliveriesMeta,
                            tone: 'warn' as const,
                            state: o.failing,
                            href: '/',
                        },
                    ]
                  : []),
              ...(queues.journalUnpublished > 0
                  ? [
                        {
                            id: 'journal',
                            title: fill(o.unpublishedJournal, { count: number(queues.journalUnpublished) }),
                            meta: o.unpublishedJournalMeta,
                            tone: 'warn' as const,
                            state: o.waiting,
                            href: '/',
                        },
                    ]
                  : []),
          ]
        : [];
    const attended = (execution: Execution): AttentionItem => {
        const condition = execution.attention?.condition ?? '';
        const where = { definition: concept(execution.definition), execution: execution.uid.slice(0, 8) };
        const due = execution.attention?.due;
        return {
            id: `execution-${execution.uid}`,
            title: execution.attention?.task ?? o.conditionTitle[condition] ?? concept(execution.definition),
            meta: due ? fill(o.executionDue, { ...where, when: shortTime(due) }) : fill(o.executionMeta, where),
            tone: STOPPING.has(condition) ? 'bad' : 'warn',
            state: o.condition[condition] ?? condition,
            href: '/',
        };
    };
    const attention: AttentionItem[] = [
        ...parts.flatMap(([key, part]) => (part.state === 'failed' ? [failed(o.parts[key], part.failure)] : [])),
        ...executions.map(attended),
        ...lanes,
    ];

    const stats: OverviewStats = [
        {
            id: 'attention',
            label: o.needAttention,
            value: counts ? number(counts.attention) : '–',
            line: counts ? fill(o.needAttentionLine, { active: number(counts.active) }) : o.failed,
        },
        {
            id: 'active',
            label: o.active,
            value: counts ? number(counts.active) : '–',
            line: counts ? fill(o.activeLine, { ended: number(counts.ended) }) : o.failed,
        },
        {
            id: 'tasks',
            label: o.openTasks,
            value: counts ? number(counts.openTasks) : '–',
            line: counts ? fill(o.openTasksLine, { unclaimed: number(counts.unclaimedTasks) }) : o.failed,
        },
        {
            id: 'cards',
            label: o.cardsToday,
            value: today ? number(today.cards) : '–',
            line: !today
                ? o.failed
                : today.cards === 0
                  ? o.noCardsToday
                  : fill(o.cardsTodayLine, { accepted: `${Math.round((100 * today.accepted) / today.cards)}%` }),
        },
    ];

    const lane = (problem: boolean, tone: 'bad' | 'warn', word: string) => (
        <StatusBadge tone={problem ? tone : 'ok'}>{problem ? word : o.ok}</StatusBadge>
    );
    const health = queues ? (
        <DefinitionList
            items={[
                {
                    id: 'committed',
                    label: o.committedToday,
                    value: today ? number(today.committed) : o.failed,
                },
                {
                    id: 'commits',
                    label: o.lane.commits,
                    value: (
                        <span className="flex flex-wrap items-center gap-2">
                            {lane(queues.held > 0, 'bad', o.held)}
                            {fill(o.laneLine.commits, {
                                intent: number(queues.intent),
                                pending: number(queues.commitPending),
                                held: number(queues.held),
                            })}
                        </span>
                    ),
                },
                {
                    id: 'timers',
                    label: o.lane.timers,
                    value: (
                        <span className="flex flex-wrap items-center gap-2">
                            {lane(queues.timersOverdue > 0, 'warn', o.behind)}
                            {fill(o.laneLine.timers, {
                                armed: number(queues.timersArmed),
                                overdue: number(queues.timersOverdue),
                            })}
                        </span>
                    ),
                },
                {
                    id: 'dispatch',
                    label: o.lane.dispatch,
                    value: fill(o.laneLine.dispatch, {
                        due: number(queues.dispatchDue),
                        open: number(queues.dispatchOpen),
                    }),
                },
                {
                    id: 'callbacks',
                    label: o.lane.callbacks,
                    value: (
                        <span className="flex flex-wrap items-center gap-2">
                            {lane(queues.deliveriesFailing > 0, 'warn', o.failing)}
                            {fill(o.laneLine.callbacks, { failing: number(queues.deliveriesFailing) })}
                        </span>
                    ),
                },
                {
                    id: 'journal',
                    label: o.lane.journal,
                    value: fill(o.laneLine.journal, { unpublished: number(queues.journalUnpublished) }),
                },
            ]}
        />
    ) : overview.queues.state === 'failed' ? (
        <FailureNote failure={overview.queues.failure} />
    ) : null;

    const started = days.reduce((sum, day) => sum + day.started, 0);

    return (
        <>
            <Head title={t.nav.overview} />
            <OverviewPage
                description={o.description}
                primary={
                    <button type="button" className={buttonVariants()} onClick={() => router.reload()}>
                        <RefreshCwIcon aria-hidden="true" />
                        {o.refresh}
                    </button>
                }
                stats={stats}
                attention={{ items: attention, empty: o.nothing }}
                charts={[
                    {
                        title: o.chart,
                        description: o.chartDescription,
                        kind: 'area',
                        data: days.map((day) => ({ at: noon(day.date), started: day.started })),
                        xKey: 'at',
                        series: [{ key: 'started', label: o.chartSeries }],
                        timeAxis: { tick: dayMonth, point: dayMonth },
                        periods: PERIODS.map((days) => ({ value: String(days), label: fill(o.period, { days }) })),
                        period: String(overview.period),
                        onPeriodChange: (days) =>
                            router.get('/', { days }, { preserveScroll: true, preserveState: true, replace: true }),
                        summary:
                            overview.days.state === 'failed'
                                ? fill(o.readFailed, { part: o.parts.days })
                                : fill(o.chartSummary, {
                                      total: number(started),
                                      days: number(days.length),
                                      today: number(today?.started ?? 0),
                                  }),
                    },
                ]}
                details={{ status: { title: o.health, children: health } }}
            />
        </>
    );
}

Overview.layout = (): FrameProps => ({ crumbs: [{ nav: 'overview' }] });
