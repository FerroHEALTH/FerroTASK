// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

import {
    buttonVariants,
    DataTable,
    DataTableFacet,
    EmptyState,
    PageHeader,
    PageTabs,
    StatusBadge,
    useFormat,
    type DataTableColumn,
    type PageSize,
} from '@ferrohealth/ui';
import { Head, Link, router } from '@inertiajs/react';
import { InboxIcon } from 'lucide-react';

import { FailureNote } from '@/components/FailureNote';
import { useConsoleMessages } from '@/lang';
import { concept, short, version } from '@/lib/definition';
import { executionTone, STOPPING } from '@/lib/execution';
import { fill } from '@/lib/format';
import type { FrameProps } from '@/types/global';
import type { Execution, Listing, Tab } from '@/types/view';

/** The tabs of the list, in the canvas's order. */
const TABS: readonly Tab[] = ['attention', 'active', 'ended', 'all'];

/** The statuses the All tab filters by (`ferrotask_operator_api::execution::STATUSES`). */
const STATUSES = [
    'planned',
    'active',
    'suspended',
    'completed',
    'cancelled',
    'abandoned',
    'failed',
    'entered_in_error',
] as const;

/** What the list's address carries beside its tab. */
type Place = {
    statuses?: readonly string[];
    order?: Listing['order'];
    trail?: readonly string[];
    size?: PageSize;
};

/** The address of `tab` with `place`: the statuses, the order, the page size and the continuations of the pages before. */
export function listHref(tab: Tab, place: Place = {}): string {
    const query = new URLSearchParams();
    if (tab !== 'attention') query.append('tab', tab);
    for (const status of place.statuses ?? []) query.append('status', status);
    if (place.order) {
        query.append('sort', place.order.key);
        query.append('order', place.order.descending ? 'desc' : 'asc');
    }
    if (place.size && place.size !== 25) query.append('size', String(place.size));
    for (const continuation of place.trail ?? []) query.append('trail', continuation);
    const text = query.toString();
    return text ? `/executions?${text}` : '/executions';
}

/** The work plan executions on the tabs Needs attention, Active, Ended and All, by their own id. */
export default function Executions({ listing }: Readonly<{ listing: Listing }>) {
    const t = useConsoleMessages();
    const e = t.executions;
    const o = t.overview;
    const { number, moment, shortTime } = useFormat();
    const counts = listing.counts.state === 'read' ? listing.counts.value : null;
    const rows = listing.page.state === 'read' ? listing.page.value.executions : [];
    const next = listing.page.state === 'read' ? listing.page.value.next : null;
    const place = { statuses: listing.statuses, order: listing.order, size: listing.size };
    const count: Record<Tab, number | undefined> = {
        attention: counts?.attention,
        active: counts?.active,
        ended: counts?.ended,
        all: undefined,
    };

    const columns: DataTableColumn<Execution>[] = [
        {
            id: 'uid',
            header: e.execution,
            enableSorting: false,
            cell: ({ row }) => (
                <Link
                    href={`/executions/${row.original.uid}`}
                    className="font-mono text-link underline-offset-4 hover:underline"
                >
                    {short(row.original.uid)}
                </Link>
            ),
        },
        {
            id: 'definition',
            header: e.workPlan,
            enableSorting: false,
            meta: { phone: 'under' },
            cell: ({ row }) => {
                const at = version(row.original.definition);
                return (
                    <span className="inline-flex flex-wrap gap-x-1 sm:flex sm:flex-col">
                        <span>{concept(row.original.definition)}</span>
                        {at ? (
                            <span className="text-xs text-muted-foreground">{fill(e.version, { version: at })}</span>
                        ) : null}
                    </span>
                );
            },
        },
        {
            id: 'attention',
            header: e.attention,
            enableSorting: false,
            meta: { phone: 'under' },
            cell: ({ row }) => {
                const attention = row.original.attention;
                if (!attention) return <span className="text-muted-foreground">{e.none}</span>;
                const word = o.condition[attention.condition] ?? attention.condition;
                const what = attention.task ?? o.conditionTitle[attention.condition] ?? word;
                return (
                    <span className="inline-flex flex-wrap items-center gap-2">
                        <StatusBadge tone={STOPPING.has(attention.condition) ? 'bad' : 'warn'}>{word}</StatusBadge>
                        <span>
                            {what}
                            {attention.refusal ? ` · ${fill(o.refusedWith, { code: attention.refusal })}` : ''}
                            {attention.due ? ` · ${shortTime(attention.due)}` : ''}
                        </span>
                    </span>
                );
            },
        },
        {
            id: 'status',
            header: e.status,
            meta: { phone: 'hide' },
            cell: ({ row }) => (
                <StatusBadge tone={executionTone(row.original.status)}>
                    {t.status[row.original.status] ?? row.original.status}
                </StatusBadge>
            ),
        },
        {
            id: 'created',
            header: e.created,
            meta: { phone: 'hide' },
            cell: ({ row }) => (
                <span className="tabular-nums text-muted-foreground">{moment(row.original.created)}</span>
            ),
        },
    ];

    const empty =
        listing.page.state === 'failed' ? (
            <FailureNote failure={listing.page.failure} />
        ) : listing.tab === 'attention' ? (
            <EmptyState
                icon={<InboxIcon aria-hidden="true" />}
                title={e.empty.attention}
                description={e.empty.attentionLine}
                action={
                    <Link href={listHref('active')} className={buttonVariants({ variant: 'outline' })}>
                        {e.empty.showActive}
                    </Link>
                }
            />
        ) : (
            <EmptyState icon={<InboxIcon aria-hidden="true" />} title={e.empty.other} description={e.empty.otherLine} />
        );

    return (
        <>
            <Head title={e.title} />
            <div className="flex flex-col gap-6">
                <PageHeader
                    title={e.title}
                    description={e.description}
                    secondary={
                        <Link href="/queues" className={buttonVariants({ variant: 'outline' })}>
                            {e.openQueues}
                        </Link>
                    }
                />
                <PageTabs
                    label={e.tabsLabel}
                    tabs={TABS.map((tab) => ({
                        title: e.tabs[tab],
                        href: listHref(tab),
                        isActive: tab === listing.tab,
                        count: count[tab],
                    }))}
                />
                {listing.counts.state === 'failed' ? <FailureNote failure={listing.counts.failure} /> : null}
                <DataTable
                    caption={e.caption}
                    columns={columns}
                    rows={rows}
                    rowId={(row) => row.uid}
                    page={{ index: listing.trail.length, size: listing.size, more: next !== null }}
                    sorting={[{ id: listing.order.key, desc: listing.order.descending }]}
                    onPageChange={({ index, size }) => {
                        if (size !== listing.size) router.get(listHref(listing.tab, { ...place, size }));
                        else if (index > listing.trail.length && next)
                            router.get(listHref(listing.tab, { ...place, trail: [...listing.trail, next] }));
                        else if (index < listing.trail.length)
                            router.get(listHref(listing.tab, { ...place, trail: listing.trail.slice(0, index) }));
                    }}
                    onSortingChange={(sorting) => {
                        const first = sorting[0];
                        const key = first?.id === 'status' ? 'status' : 'created';
                        router.get(
                            listHref(listing.tab, { ...place, order: { key, descending: first?.desc ?? false } }),
                        );
                    }}
                    empty={empty}
                    filters={
                        listing.tab === 'all' ? (
                            <DataTableFacet
                                title={e.statusFilter}
                                options={STATUSES.map((status) => ({
                                    value: status,
                                    label: t.status[status] ?? status,
                                }))}
                                selected={listing.statuses}
                                onChange={(statuses) => router.get(listHref('all', { ...place, statuses }))}
                                clearLabel={e.clear}
                            />
                        ) : undefined
                    }
                />
                {listing.tab === 'ended' && counts ? (
                    <p className="text-sm text-muted-foreground">
                        {fill(e.endedFoot, { ended: number(counts.ended) })}
                    </p>
                ) : null}
            </div>
        </>
    );
}

Executions.layout = (): FrameProps => ({ crumbs: [{ nav: 'executions' }] });
