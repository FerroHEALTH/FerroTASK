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
import { FileStackIcon } from 'lucide-react';

import { FailureNote } from '@/components/FailureNote';
import { useConsoleMessages } from '@/lang';
import { concept, definitionHref, LIFECYCLE_STATES, lifecycleTone } from '@/lib/definition';
import type { FrameProps } from '@/types/global';
import type { Definition, DefinitionListing, DefinitionTab, LifecycleState } from '@/types/view';

/** The tabs of the lists, in the sidebar's order. */
const TABS: readonly DefinitionTab[] = ['all', 'workPlans', 'modules', 'taskDefinitions'];

/** The address segment of each tab after `/definitions`. */
const SEGMENT: Record<DefinitionTab, string> = {
    all: '',
    workPlans: '/work-plans',
    modules: '/modules',
    taskDefinitions: '/task-definitions',
};

/** What a list's address carries beside its tab. */
type Place = {
    lifecycle?: LifecycleState | null;
    order?: DefinitionListing['order'];
    page?: number;
    size?: PageSize;
};

/** The address of `tab` with `place`: the lifecycle state, the order, the zero-based page and its size. */
export function definitionsHref(tab: DefinitionTab, place: Place = {}): string {
    const query = new URLSearchParams();
    if (place.lifecycle) query.append('lifecycle', place.lifecycle);
    if (place.order) {
        query.append('sort', place.order.key);
        query.append('order', place.order.descending ? 'desc' : 'asc');
    }
    if (place.page) query.append('page', String(place.page));
    if (place.size && place.size !== 25) query.append('size', String(place.size));
    const text = query.toString();
    return `/definitions${SEGMENT[tab]}${text ? `?${text}` : ''}`;
}

/** The sort key a column orders by, where the server sorts by it. */
function sortKey(column: string | undefined): DefinitionListing['order']['key'] {
    if (column === 'id') return 'definition';
    if (column === 'kind') return 'kind';
    return 'uploaded';
}

/** The work plans, decision modules and task definitions, by kind and lifecycle state, with no patient data. */
export default function Definitions({ listing }: Readonly<{ listing: DefinitionListing }>) {
    const t = useConsoleMessages().definitions;
    const { moment } = useFormat();
    const rows = listing.listed.state === 'read' ? listing.listed.value.definitions : [];
    const more = listing.listed.state === 'read' && listing.listed.value.more;
    const place = { lifecycle: listing.lifecycle, order: listing.order, size: listing.size };
    const column = listing.order.key === 'definition' ? 'id' : listing.order.key;

    const columns: DataTableColumn<Definition>[] = [
        {
            id: 'id',
            header: t.name,
            cell: ({ row }) => (
                <span className="flex flex-col">
                    <Link
                        href={definitionHref(row.original.id)}
                        className="font-medium text-link underline-offset-4 hover:underline"
                    >
                        {concept(row.original.id)}
                    </Link>
                    <span className="font-mono text-xs break-all text-muted-foreground">{row.original.id}</span>
                </span>
            ),
        },
        {
            id: 'kind',
            header: t.kind,
            meta: { phone: 'under' },
            cell: ({ row }) => (row.original.kind ? t.kinds[row.original.kind] : t.unknownKind),
        },
        {
            id: 'version',
            header: t.version,
            enableSorting: false,
            meta: { phone: 'hide' },
            cell: ({ row }) => <span className="font-mono tabular-nums">{row.original.version}</span>,
        },
        {
            id: 'lifecycle',
            header: t.lifecycle,
            enableSorting: false,
            meta: { phone: 'under' },
            cell: ({ row }) =>
                row.original.lifecycle ? (
                    <StatusBadge tone={lifecycleTone(row.original.lifecycle)}>
                        {t.states[row.original.lifecycle] ?? row.original.lifecycle}
                    </StatusBadge>
                ) : (
                    <span className="text-muted-foreground">{t.noState}</span>
                ),
        },
        {
            id: 'approval',
            header: t.approval,
            enableSorting: false,
            meta: { phone: 'hide' },
            cell: ({ row }) => t.approvals[row.original.approval] ?? row.original.approval,
        },
        {
            id: 'authors',
            header: t.authors,
            enableSorting: false,
            meta: { phone: 'hide' },
            cell: ({ row }) => row.original.authors.join(', '),
        },
        {
            id: 'uploaded',
            header: t.uploaded,
            meta: { phone: 'hide' },
            cell: ({ row }) => (
                <span className="tabular-nums text-muted-foreground">{moment(row.original.uploaded)}</span>
            ),
        },
    ];

    const empty =
        listing.listed.state === 'failed' ? (
            <FailureNote failure={listing.listed.failure} />
        ) : listing.lifecycle ? (
            <EmptyState
                icon={<FileStackIcon aria-hidden="true" />}
                title={t.empty.filtered}
                description={t.empty.filteredLine}
                action={
                    <Link
                        href={definitionsHref(listing.tab, { order: listing.order, size: listing.size })}
                        className={buttonVariants({ variant: 'outline' })}
                    >
                        {t.clear}
                    </Link>
                }
            />
        ) : (
            <EmptyState icon={<FileStackIcon aria-hidden="true" />} title={t.empty.title} description={t.empty.line} />
        );

    return (
        <>
            <Head title={t.title[listing.tab]} />
            <div className="flex flex-col gap-6">
                <PageHeader title={t.title[listing.tab]} description={t.description[listing.tab]} />
                <PageTabs
                    label={t.tabsLabel}
                    tabs={TABS.map((tab) => ({
                        title: t.tabs[tab],
                        href: definitionsHref(tab, { lifecycle: listing.lifecycle }),
                        isActive: tab === listing.tab,
                    }))}
                />
                <DataTable
                    caption={t.caption}
                    columns={columns}
                    rows={rows}
                    rowId={(row) => row.hash}
                    page={{ index: listing.page, size: listing.size, more }}
                    sorting={[{ id: column, desc: listing.order.descending }]}
                    onPageChange={({ index, size }) =>
                        router.get(
                            definitionsHref(listing.tab, {
                                ...place,
                                size,
                                page: size === listing.size ? index : 0,
                            }),
                        )
                    }
                    onSortingChange={(sorting) => {
                        const first = sorting[0];
                        router.get(
                            definitionsHref(listing.tab, {
                                ...place,
                                order: { key: sortKey(first?.id), descending: first?.desc ?? false },
                            }),
                        );
                    }}
                    empty={empty}
                    optionalColumns={['approval', 'authors']}
                    hiddenColumns={['approval', 'authors']}
                    filters={
                        <DataTableFacet
                            title={t.lifecycleFilter}
                            options={LIFECYCLE_STATES.map((state) => ({
                                value: state,
                                label: t.states[state] ?? state,
                            }))}
                            selected={listing.lifecycle ? [listing.lifecycle] : []}
                            onChange={(selected) => {
                                const picked = selected.find((state) => state !== listing.lifecycle);
                                const lifecycle = LIFECYCLE_STATES.find((state) => state === picked) ?? null;
                                router.get(definitionsHref(listing.tab, { ...place, lifecycle }));
                            }}
                            clearLabel={t.clear}
                        />
                    }
                />
            </div>
        </>
    );
}

Definitions.layout = ({ listing }: Readonly<{ listing: DefinitionListing }>): FrameProps => ({
    crumbs:
        listing.tab === 'all'
            ? [{ nav: 'definitions' }]
            : [{ nav: 'definitions', href: '/definitions' }, { nav: listing.tab }],
});
