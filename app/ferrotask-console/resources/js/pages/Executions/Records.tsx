// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

import {
    Button,
    buttonVariants,
    CopyButton,
    DataTable,
    DefinitionList,
    EmptyState,
    PageHeader,
    PageTabs,
    Sheet,
    SheetContent,
    SheetDescription,
    SheetFooter,
    SheetHeader,
    SheetTitle,
    StatusBadge,
    useFormat,
    type DataTableColumn,
} from '@ferrohealth/ui';
import { Head, Link } from '@inertiajs/react';
import { InboxIcon } from 'lucide-react';
import { useState, type ReactNode } from 'react';

import { executionCrumbs, useExecutionLine } from '@/components/ExecutionParts';
import { FailureNote } from '@/components/FailureNote';
import { useConsoleMessages } from '@/lang';
import { short } from '@/lib/definition';
import { executionTone } from '@/lib/execution';
import { fill } from '@/lib/format';
import type { FrameProps } from '@/types/global';
import type { ExecutionRecord, Failure, Held, ItemRecord, Part, PlanRecord, Proposed, RecordsTab } from '@/types/view';

/** The records tabs, in the canvas's order. */
const TABS: readonly RecordsTab[] = ['items', 'plans', 'proposals', 'holds'];

type Props = { execution: Part<ExecutionRecord>; tab: RecordsTab };

/** A table of one kind of record, every row on one page. */
function RecordTable<T extends object>({
    caption,
    columns,
    rows,
    rowId,
    empty,
}: Readonly<{
    caption: string;
    columns: DataTableColumn<T>[];
    rows: T[];
    rowId: (row: T) => string;
    empty: ReactNode;
}>) {
    return (
        <DataTable
            caption={caption}
            columns={columns}
            rows={rows}
            rowId={rowId}
            page={{ index: 0, size: 25, total: Math.min(rows.length, 25) }}
            sorting={[]}
            onPageChange={() => undefined}
            onSortingChange={() => undefined}
            empty={empty}
        />
    );
}

/** The record of one item execution in a sheet: the members section 12 lists, never a person or a value. */
function ItemSheet({
    item,
    execution,
    onClose,
}: Readonly<{ item: ItemRecord | null; execution: ExecutionRecord; onClose: () => void }>) {
    const t = useConsoleMessages();
    const x = t.execution;
    const { time } = useFormat();
    const at = (value: string | null) => (value ? time(value) : x.none);
    const proposals = item ? execution.proposals.filter((proposal) => proposal.target === item.itemId).length : 0;
    const holds = item ? execution.holds.filter((hold) => hold.target === item.itemId).length : 0;
    return (
        <Sheet open={item !== null} onOpenChange={(open) => (open ? undefined : onClose())}>
            <SheetContent size="md">
                {item ? (
                    <>
                        <SheetHeader>
                            <SheetTitle>{item.itemId}</SheetTitle>
                            <SheetDescription>
                                {fill(x.record, {
                                    kind: (x.kinds[item.kind] ?? item.kind).toLowerCase(),
                                    number: item.number,
                                })}
                            </SheetDescription>
                        </SheetHeader>
                        <div
                            className="flex flex-col gap-6 overflow-y-auto px-4"
                            role="region"
                            aria-label={item.itemId}
                            tabIndex={0}
                        >
                            <DefinitionList
                                items={[
                                    { id: 'item', label: x.definitionItem, value: item.itemId },
                                    {
                                        id: 'uid',
                                        label: x.recordUid,
                                        value: <span className="font-mono">{item.uid}</span>,
                                    },
                                    {
                                        id: 'plan',
                                        label: x.planExecution,
                                        value: <span className="font-mono">{item.plan}</span>,
                                    },
                                    {
                                        id: 'state',
                                        label: x.state,
                                        value: (
                                            <StatusBadge tone={item.overdue ? 'warn' : executionTone(item.state)}>
                                                {t.status[item.state] ?? item.state}
                                            </StatusBadge>
                                        ),
                                    },
                                    { id: 'number', label: x.number, value: item.number },
                                    { id: 'iteration', label: x.iteration, value: item.iteration ?? x.none },
                                    { id: 'priority', label: x.priority, value: item.priority ?? x.none },
                                    { id: 'branch', label: x.branch, value: item.branch ?? x.none },
                                    {
                                        id: 'added',
                                        label: x.added,
                                        value: item.added.length > 0 ? item.added.join(', ') : x.none,
                                    },
                                ]}
                            />
                            <section aria-labelledby="times" className="flex flex-col gap-2">
                                <h3 id="times" className="text-sm font-semibold">
                                    {x.times}
                                </h3>
                                <DefinitionList
                                    items={[
                                        { id: 'available', label: x.available, value: at(item.available) },
                                        { id: 'earliest', label: x.earliest, value: at(item.earliest) },
                                        { id: 'due', label: x.dueLabel, value: at(item.due) },
                                        { id: 'start', label: x.startedLabel, value: at(item.start) },
                                        { id: 'end', label: x.endedLabel, value: at(item.end) },
                                    ]}
                                />
                            </section>
                            <section aria-labelledby="targets" className="flex flex-col gap-2">
                                <h3 id="targets" className="text-sm font-semibold">
                                    {x.proposalsAndHolds}
                                </h3>
                                <p className="text-sm text-muted-foreground">
                                    {proposals + holds === 0 ? x.noneTargets : fill(x.targets, { proposals, holds })}
                                </p>
                            </section>
                            <p className="text-sm text-muted-foreground">{x.keptOut}</p>
                        </div>
                        <SheetFooter>
                            <CopyButton text={item.uid} label={x.recordUid} />
                            <Button variant="outline" onClick={onClose}>
                                {x.close}
                            </Button>
                        </SheetFooter>
                    </>
                ) : null}
            </SheetContent>
        </Sheet>
    );
}

/** The records of one execution: its item and plan executions, proposals and holds. */
function Tables({ execution, tab }: Readonly<{ execution: ExecutionRecord; tab: RecordsTab }>) {
    const t = useConsoleMessages();
    const x = t.execution;
    const { time } = useFormat();
    const [picked, setPicked] = useState<ItemRecord | null>(null);
    const state = (value: string, overdue = false) => (
        <StatusBadge tone={overdue ? 'warn' : executionTone(value)}>{t.status[value] ?? value}</StatusBadge>
    );
    const quiet = (text: string) => <span className="text-muted-foreground">{text}</span>;
    const itemTimes = (item: ItemRecord) =>
        item.end
            ? fill(x.endedAt, { when: time(item.end) })
            : item.due
              ? fill(x.due, { when: time(item.due) })
              : item.available
                ? fill(x.availableAt, { when: time(item.available) })
                : x.none;

    if (tab === 'items') {
        const columns: DataTableColumn<ItemRecord>[] = [
            {
                id: 'item',
                header: x.item,
                enableSorting: false,
                cell: ({ row }) => (
                    <button
                        type="button"
                        className="font-mono text-link underline-offset-4 hover:underline"
                        aria-label={fill(x.open, { item: row.original.itemId })}
                        onClick={() => setPicked(row.original)}
                    >
                        {row.original.itemId}
                    </button>
                ),
            },
            {
                id: 'kind',
                header: x.kind,
                enableSorting: false,
                meta: { phone: 'hide' },
                cell: ({ row }) => quiet(x.kinds[row.original.kind] ?? row.original.kind),
            },
            {
                id: 'state',
                header: x.state,
                enableSorting: false,
                meta: { phone: 'under' },
                cell: ({ row }) => state(row.original.state, row.original.overdue),
            },
            {
                id: 'iteration',
                header: x.iteration,
                enableSorting: false,
                meta: { phone: 'hide' },
                cell: ({ row }) => row.original.iteration ?? quiet(x.none),
            },
            {
                id: 'times',
                header: x.times,
                enableSorting: false,
                meta: { phone: 'under' },
                cell: ({ row }) => (
                    <span className="tabular-nums text-muted-foreground">{itemTimes(row.original)}</span>
                ),
            },
        ];
        return (
            <>
                <RecordTable
                    caption={x.tabs.items}
                    columns={columns}
                    rows={execution.items}
                    rowId={(row) => row.uid}
                    empty={<EmptyState icon={<InboxIcon aria-hidden="true" />} title={t.executions.empty.other} />}
                />
                <ItemSheet item={picked} execution={execution} onClose={() => setPicked(null)} />
            </>
        );
    }
    if (tab === 'plans') {
        const columns: DataTableColumn<PlanRecord>[] = [
            { id: 'plan', header: x.plan, enableSorting: false, cell: ({ row }) => row.original.planId },
            {
                id: 'uid',
                header: x.recordUid,
                enableSorting: false,
                meta: { phone: 'hide' },
                cell: ({ row }) => <span className="font-mono text-sm">{short(row.original.uid)}</span>,
            },
            {
                id: 'status',
                header: x.state,
                enableSorting: false,
                meta: { phone: 'under' },
                cell: ({ row }) => state(row.original.status),
            },
            {
                id: 'items',
                header: x.items,
                enableSorting: false,
                meta: { phone: 'hide' },
                cell: ({ row }) => row.original.items,
            },
            {
                id: 'times',
                header: x.times,
                enableSorting: false,
                meta: { phone: 'under' },
                cell: ({ row }) =>
                    quiet(
                        [
                            row.original.start ? fill(x.started, { when: time(row.original.start) }) : null,
                            row.original.end ? fill(x.endedAt, { when: time(row.original.end) }) : null,
                        ]
                            .filter((part) => part !== null)
                            .join(' · ') || x.none,
                    ),
            },
        ];
        return (
            <>
                <RecordTable
                    caption={x.tabs.plans}
                    columns={columns}
                    rows={execution.plans}
                    rowId={(row) => row.uid}
                    empty={<EmptyState icon={<InboxIcon aria-hidden="true" />} title={t.executions.empty.other} />}
                />
                <p className="text-sm text-muted-foreground">{x.plansLine}</p>
            </>
        );
    }
    if (tab === 'proposals') {
        const columns: DataTableColumn<Proposed>[] = [
            { id: 'kind', header: x.kind, enableSorting: false, cell: ({ row }) => row.original.kind },
            {
                id: 'target',
                header: x.target,
                enableSorting: false,
                meta: { phone: 'under' },
                cell: ({ row }) => <span className="font-mono text-sm">{row.original.target}</span>,
            },
            {
                id: 'transition',
                header: x.transition,
                enableSorting: false,
                meta: { phone: 'hide' },
                cell: ({ row }) => row.original.transition ?? quiet(x.none),
            },
            {
                id: 'state',
                header: x.state,
                enableSorting: false,
                meta: { phone: 'under' },
                cell: ({ row }) => state(row.original.state),
            },
            {
                id: 'proposed',
                header: x.proposed,
                enableSorting: false,
                meta: { phone: 'hide' },
                cell: ({ row }) => quiet(time(row.original.created)),
            },
            {
                id: 'decided',
                header: x.decided,
                enableSorting: false,
                meta: { phone: 'hide' },
                cell: ({ row }) => quiet(row.original.decided ? time(row.original.decided) : x.none),
            },
        ];
        return (
            <>
                <RecordTable
                    caption={x.tabs.proposals}
                    columns={columns}
                    rows={execution.proposals}
                    rowId={(row) => row.uid}
                    empty={
                        <EmptyState
                            icon={<InboxIcon aria-hidden="true" />}
                            title={x.noProposals}
                            description={x.noProposalsLine}
                        />
                    }
                />
                {execution.proposals.length > 0 ? (
                    <p className="text-sm text-muted-foreground">{x.proposalsLine}</p>
                ) : null}
            </>
        );
    }
    const columns: DataTableColumn<Held>[] = [
        {
            id: 'target',
            header: x.target,
            enableSorting: false,
            cell: ({ row }) => <span className="font-mono text-sm">{row.original.target}</span>,
        },
        {
            id: 'cause',
            header: x.cause,
            enableSorting: false,
            meta: { phone: 'under' },
            cell: ({ row }) => row.original.cause,
        },
        {
            id: 'outcome',
            header: x.outcome,
            enableSorting: false,
            meta: { phone: 'hide' },
            cell: ({ row }) => row.original.outcome,
        },
        {
            id: 'state',
            header: x.state,
            enableSorting: false,
            meta: { phone: 'under' },
            cell: ({ row }) => state(row.original.state),
        },
        {
            id: 'until',
            header: x.until,
            enableSorting: false,
            meta: { phone: 'hide' },
            cell: ({ row }) => quiet(row.original.until ? time(row.original.until) : x.none),
        },
        {
            id: 'set',
            header: x.set,
            enableSorting: false,
            meta: { phone: 'hide' },
            cell: ({ row }) => quiet(time(row.original.created)),
        },
    ];
    return (
        <RecordTable
            caption={x.tabs.holds}
            columns={columns}
            rows={execution.holds}
            rowId={(row) => row.uid}
            empty={
                <EmptyState
                    icon={<InboxIcon aria-hidden="true" />}
                    title={x.noHolds}
                    description={x.noHoldsLine}
                    action={
                        <Link
                            href={`/executions/${execution.uid}/records`}
                            className={buttonVariants({ variant: 'outline' })}
                        >
                            {x.backToItems}
                        </Link>
                    }
                />
            }
        />
    );
}

/** The heading of the records page of a read execution. */
function Heading({ execution }: Readonly<{ execution: ExecutionRecord }>) {
    const x = useConsoleMessages().execution;
    return (
        <PageHeader
            title={short(execution.uid)}
            description={useExecutionLine(execution)}
            secondary={
                <Link href={`/executions/${execution.uid}`} className={buttonVariants({ variant: 'outline' })}>
                    {x.graph}
                </Link>
            }
        />
    );
}

/** The records of one execution, a tab per kind. */
export default function Records({ execution, tab }: Readonly<Props>) {
    const t = useConsoleMessages();
    const x = t.execution;
    const read = execution.state === 'read' ? execution.value : null;
    const failure: Failure | null = execution.state === 'failed' ? execution.failure : null;
    const count: Record<RecordsTab, number> = read
        ? {
              items: read.items.length,
              plans: read.plans.length,
              proposals: read.proposals.length,
              holds: read.holds.length,
          }
        : { items: 0, plans: 0, proposals: 0, holds: 0 };
    return (
        <>
            <Head title={read ? `${short(read.uid)} · ${x.records}` : x.records} />
            <div className="flex flex-col gap-6">
                {read ? (
                    <>
                        <Heading execution={read} />
                        <PageTabs
                            label={x.recordsLabel}
                            tabs={TABS.map((each) => ({
                                title: x.tabs[each],
                                href:
                                    each === 'items'
                                        ? `/executions/${read.uid}/records`
                                        : `/executions/${read.uid}/records/${each}`,
                                isActive: each === tab,
                                count: count[each],
                            }))}
                        />
                        <Tables execution={read} tab={tab} />
                    </>
                ) : failure ? (
                    <FailureNote failure={failure} />
                ) : null}
            </div>
        </>
    );
}

Records.layout = ({ execution }: Readonly<Props>): FrameProps => ({
    crumbs:
        execution.state === 'read'
            ? executionCrumbs(execution.value.uid, 'records')
            : [{ nav: 'executions', href: '/executions' }],
});
