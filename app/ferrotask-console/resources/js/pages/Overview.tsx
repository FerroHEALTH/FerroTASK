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
    type OverviewStats,
} from '@ferrohealth/ui';
import { Head, Link } from '@inertiajs/react';

import { FailureNote } from '@/components/FailureNote';
import { useQueryColumns } from '@/components/QueryCells';
import { useConsoleMessages } from '@/lang';
import { fill } from '@/lib/format';
import { toneOf } from '@/lib/health';
import { millis, percent, unanswered } from '@/lib/queries';
import type { FrameProps } from '@/types/global';
import type {
    Deployment,
    Failure,
    Federation,
    FederationNode,
    Health,
    Incident,
    Part,
    QueryFigures,
} from '@/types/view';

/** The Overview's props (`views::overview::Overview`). */
type Props = {
    overview: {
        federation: Part<Federation>;
        incidents: Part<{ open: Incident[] }>;
        deployment: Part<Deployment>;
        storedQueries: Part<number>;
        queries: Part<QueryFigures>;
    };
};

/** The states a node's count is shown for in the status card, worst first. */
const STATES: readonly Health[] = ['unreachable', 'degraded', 'excluded', 'reachable', 'notProbed'];

/** The federation as the replica sees it: four figures, what needs attention, queries per hour, the state and the newest queries. */
export default function Overview({ overview }: Readonly<Props>) {
    const t = useConsoleMessages();
    const o = t.overview;
    const { number, moment, shortTime } = useFormat();
    const recentColumns = useQueryColumns(false);
    const figures = overview.queries.state === 'read' ? overview.queries.value : null;
    const summary = figures?.summary ?? null;
    const federation = overview.federation.state === 'read' ? overview.federation.value : null;
    const incidents = overview.incidents.state === 'read' ? overview.incidents.value.open : [];
    const nodes = federation?.organisations.flatMap((organisation) => organisation.nodes) ?? [];
    const services = federation?.services ?? [];
    const count = (health: FederationNode['health']) => nodes.filter((node) => node.health === health).length;
    const replica =
        federation?.replica ?? (overview.deployment.state === 'read' ? overview.deployment.value.replica : null);

    const failed = (id: string, part: string, failure: Failure): AttentionItem => ({
        id: `failed-${id}`,
        title: fill(o.readFailed, { part }),
        meta: t.failure[failure.kind] ?? undefined,
        tone: 'bad',
        state: o.failed,
        href: '/',
    });
    const attention: AttentionItem[] = [
        ...(overview.federation.state === 'failed'
            ? [failed('federation', o.parts.federation, overview.federation.failure)]
            : []),
        ...(overview.incidents.state === 'failed'
            ? [failed('incidents', o.parts.incidents, overview.incidents.failure)]
            : []),
        ...(overview.queries.state === 'failed' ? [failed('queries', o.parts.queries, overview.queries.failure)] : []),
        ...nodes
            .filter((node) => node.health === 'unreachable' || node.health === 'degraded')
            .map((node) => ({
                id: `node-${node.id}`,
                title: fill(o.node, { node: node.id }),
                meta: node.systemId ?? undefined,
                tone: toneOf(node.health),
                state: t.health[node.health],
                href: `/nodes/${node.id}`,
            })),
        ...services
            .filter((service) => service.health === 'unreachable' || service.health === 'degraded')
            .map((service) => ({
                id: `service-${service.key}`,
                title: t.services.names[service.key] ?? service.key,
                meta: service.fault ? (t.services.faults[service.fault] ?? service.fault) : undefined,
                tone: toneOf(service.health),
                state: t.health[service.health],
                href: `/services/${service.key}`,
            })),
        ...incidents.map((incident) => ({
            id: `incident-${incident.sequence}`,
            title: t.incidents[incident.kind] ?? incident.kind,
            meta: `${[...incident.nodes, ...incident.endpoints].join(', ')} · ${moment(incident.at)}`,
            tone: 'warn' as const,
            state: o.incident,
            href: '/integrity',
        })),
    ];

    const stats: OverviewStats = [
        {
            id: 'nodes',
            label: o.nodesReachable,
            value: federation ? fill(o.nodesOf, { reachable: count('reachable'), total: nodes.length }) : '–',
            line: federation
                ? fill(o.nodesLine, { unreachable: count('unreachable'), excluded: count('excluded') })
                : o.unknownLine,
        },
        {
            id: 'queries',
            label: o.queriesToday,
            value: summary ? number(summary.queries) : '–',
            line: o.queriesTodayLine,
        },
        {
            id: 'median',
            label: o.medianAnswer,
            value: summary?.medianMs == null ? '–' : millis(summary.medianMs, number),
            line: summary?.p95Ms == null ? o.unknownLine : fill(o.medianLine, { p95: millis(summary.p95Ms, number) }),
        },
        {
            id: 'complete',
            label: o.completeAnswers,
            value: summary ? percent(summary.results.complete, summary.queries) : '–',
            line: summary
                ? fill(o.completeLine, { partial: number(summary.results.partial), other: number(unanswered(summary)) })
                : o.unknownLine,
        },
    ];

    const hourly = figures?.summary.hourly ?? [];
    const status =
        overview.federation.state === 'failed' ? (
            <FailureNote failure={overview.federation.failure} />
        ) : (
            <DefinitionList
                items={[
                    {
                        id: 'organisations',
                        label: o.organisations,
                        value: number(overview.federation.value.organisations.length),
                    },
                    {
                        id: 'nodes',
                        label: o.nodes,
                        value: (
                            <span className="flex flex-wrap items-center gap-2">
                                {STATES.filter((health) => count(health) > 0).map((health) => (
                                    <StatusBadge key={health} tone={toneOf(health)}>
                                        {`${number(count(health))} ${t.health[health].toLowerCase()}`}
                                    </StatusBadge>
                                ))}
                                {nodes.length === 0 ? o.noNodes : null}
                            </span>
                        ),
                    },
                    {
                        id: 'services',
                        label: t.nav.services,
                        value: (
                            <span className="flex flex-wrap items-center gap-2">
                                {STATES.map(
                                    (health) =>
                                        [
                                            health,
                                            services.filter((service) => service.health === health).length,
                                        ] as const,
                                )
                                    .filter(([, many]) => many > 0)
                                    .map(([health, many]) => (
                                        <StatusBadge key={health} tone={toneOf(health)}>
                                            {`${number(many)} ${t.health[health].toLowerCase()}`}
                                        </StatusBadge>
                                    ))}
                                {services.length === 0 ? o.noServices : null}
                            </span>
                        ),
                    },
                    {
                        id: 'stored',
                        label: o.storedQueries,
                        value:
                            overview.storedQueries.state === 'read'
                                ? fill(o.storedCount, { count: number(overview.storedQueries.value) })
                                : '–',
                    },
                ]}
            />
        );

    return (
        <>
            <Head title={t.nav.overview} />
            <OverviewPage
                description={replica ? fill(o.line, { replica }) : o.lineUnknown}
                primary={
                    <Link href="/queries/run" className={buttonVariants()}>
                        {o.runQuery}
                    </Link>
                }
                stats={stats}
                attention={{ items: attention, empty: o.allClear }}
                charts={[
                    {
                        title: o.perHour,
                        data: hourly,
                        xKey: 'hour',
                        series: [{ key: 'queries', label: o.queries }],
                        summary: summary
                            ? fill(o.perHourSummary, {
                                  count: number(summary.queries),
                                  peak: number(Math.max(0, ...hourly.map((hour) => hour.queries))),
                              })
                            : fill(o.readFailed, { part: o.parts.queries }),
                        formatX: (hour) => shortTime(String(hour)),
                    },
                ]}
                details={{
                    status: {
                        title: o.federation,
                        link: { label: o.organisations, href: '/organisations' },
                        children: status,
                    },
                    table: {
                        title: o.recent,
                        link: { label: o.viewAll, href: '/queries' },
                        children:
                            overview.queries.state === 'failed' ? (
                                <FailureNote failure={overview.queries.failure} />
                            ) : (
                                <DataTable
                                    caption={o.recentCaption}
                                    columns={recentColumns}
                                    rows={overview.queries.value.recent}
                                    rowId={(row) => row.id}
                                    page={{ index: 0, size: 25, total: overview.queries.value.recent.length }}
                                    sorting={[]}
                                    onSortingChange={() => undefined}
                                    onPageChange={() => undefined}
                                    empty={
                                        <p className="py-6 text-center text-sm text-muted-foreground">{o.noQueries}</p>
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
