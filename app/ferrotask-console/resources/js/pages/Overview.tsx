// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

import {
    buttonVariants,
    DataTable,
    DefinitionList,
    OverviewPage,
    StatusBadge,
    useFormat,
    type AttentionItem,
    type DataTableColumn,
    type OverviewStats,
} from '@ferrohealth/ui';
import { Head, router } from '@inertiajs/react';
import { RefreshCwIcon } from 'lucide-react';

import { FailureNote } from '@/components/FailureNote';
import { useConsoleMessages } from '@/lang';
import { concept } from '@/lib/definition';
import { fill } from '@/lib/format';
import type { FrameProps } from '@/types/global';
import type { Counts, Execution, Failure, ModuleCards, Part, Queues } from '@/types/view';

/** The Overview's props (`views::overview::Overview`). */
type Props = {
    overview: {
        counts: Part<Counts>;
        attention: Part<Execution[]>;
        queues: Part<Queues>;
        cards: Part<ModuleCards[]>;
    };
};

/** The executions running now, what needs the operator, cards per decision module, the lanes and the oldest executions that need attention. */
export default function Overview({ overview }: Readonly<Props>) {
    const t = useConsoleMessages();
    const o = t.overview;
    const { number, moment } = useFormat();
    const counts = overview.counts.state === 'read' ? overview.counts.value : null;
    const queues = overview.queues.state === 'read' ? overview.queues.value : null;
    const cards = overview.cards.state === 'read' ? overview.cards.value : [];
    const executions = overview.attention.state === 'read' ? overview.attention.value : [];
    const total = cards.reduce(
        (sum, module) => ({
            cards: sum.cards + module.cards,
            accepted: sum.accepted + module.accepted,
            overridden: sum.overridden + module.overridden,
        }),
        { cards: 0, accepted: 0, overridden: 0 },
    );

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
        ['cards', overview.cards],
    ] as const;
    const attention: AttentionItem[] = [
        ...parts.flatMap(([key, part]) => (part.state === 'failed' ? [failed(o.parts[key], part.failure)] : [])),
        ...(queues && queues.held > 0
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
        ...(queues && queues.timersOverdue > 0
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
        ...(queues && queues.deliveriesFailing > 0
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
        ...(queues && queues.journalUnpublished > 0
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
        ...executions.map((execution) => ({
            id: `execution-${execution.uid}`,
            title: concept(execution.definition),
            meta: fill(o.started, { when: moment(execution.created) }),
            tone: 'warn' as const,
            state: o.executionAttention,
            href: '/',
        })),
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
            id: 'commits',
            label: o.commitPoints,
            value: queues ? number(queues.intent + queues.commitPending + queues.held) : '–',
            line: queues
                ? fill(o.commitPointsLine, { held: number(queues.held), pending: number(queues.commitPending) })
                : o.failed,
        },
        {
            id: 'cards',
            label: o.cards,
            value: overview.cards.state === 'read' ? number(total.cards) : '–',
            line:
                overview.cards.state === 'failed'
                    ? o.failed
                    : total.cards === 0
                      ? o.noCards
                      : fill(o.cardsLine, { accepted: `${Math.round((100 * total.accepted) / total.cards)}%` }),
        },
    ];

    const lane = (problem: boolean, tone: 'bad' | 'warn', word: string) => (
        <StatusBadge tone={problem ? tone : 'ok'}>{problem ? word : o.ok}</StatusBadge>
    );
    const lanes = queues ? (
        <DefinitionList
            items={[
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
                    id: 'dispatch',
                    label: o.lane.dispatch,
                    value: fill(o.laneLine.dispatch, {
                        due: number(queues.dispatchDue),
                        open: number(queues.dispatchOpen),
                    }),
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

    const columns: DataTableColumn<Execution>[] = [
        {
            id: 'definition',
            header: o.definition,
            cell: ({ row }) => <span className="font-medium">{concept(row.original.definition)}</span>,
        },
        {
            id: 'execution',
            header: o.execution,
            cell: ({ row }) => <code className="text-xs">{row.original.uid.slice(0, 8)}</code>,
        },
        {
            id: 'state',
            header: o.state,
            cell: ({ row }) => (
                <StatusBadge tone="warn">{t.status[row.original.status] ?? row.original.status}</StatusBadge>
            ),
        },
        { id: 'started', header: o.startedAt, cell: ({ row }) => moment(row.original.created) },
    ];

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
                        kind: 'stacked-bars',
                        data: cards.map((module) => ({
                            module: module.definition,
                            accepted: module.accepted,
                            overridden: module.overridden,
                        })),
                        xKey: 'module',
                        series: [
                            { key: 'accepted', label: o.accepted },
                            { key: 'overridden', label: o.overridden },
                        ],
                        summary:
                            overview.cards.state === 'failed'
                                ? fill(o.readFailed, { part: o.parts.cards })
                                : cards.length === 0
                                  ? o.chartEmpty
                                  : fill(o.chartSummary, {
                                        modules: number(cards.length),
                                        cards: number(total.cards),
                                        accepted: number(total.accepted),
                                        overridden: number(total.overridden),
                                    }),
                        formatX: concept,
                    },
                ]}
                details={{
                    status: { title: o.lanes, children: lanes },
                    table: {
                        title: o.oldest,
                        children:
                            overview.attention.state === 'failed' ? (
                                <FailureNote failure={overview.attention.failure} />
                            ) : (
                                <DataTable
                                    caption={o.oldest}
                                    columns={columns}
                                    rows={executions}
                                    rowId={(row) => row.uid}
                                    page={{ index: 0, size: 25, total: executions.length }}
                                    sorting={[]}
                                    onSortingChange={() => undefined}
                                    onPageChange={() => undefined}
                                    empty={
                                        <p className="py-6 text-center text-sm text-muted-foreground">{o.nothing}</p>
                                    }
                                />
                            ),
                    },
                }}
            />
        </>
    );
}

Overview.layout = (): FrameProps => ({ crumbs: [{ nav: 'overview' }] });
