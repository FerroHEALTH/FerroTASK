// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

import {
    Alert,
    AlertDescription,
    AlertTitle,
    DataTable,
    StatusBadge,
    useFormat,
    type DataTableColumn,
    type DataTableOpenEndedPage,
    type PageSize,
} from '@ferrohealth/ui';
import { AlertTriangleIcon } from 'lucide-react';

import { useConsoleMessages } from '@/lang';
import { concept, short, version } from '@/lib/definition';
import { executionTone } from '@/lib/execution';
import { fill } from '@/lib/format';
import type { FrameCrumb } from '@/types/global';
import type { Alarm, ExecutionRecord, HistoryEvent } from '@/types/view';

/** The line under an execution's title: its work plan and version, its status and since when. */
export function useExecutionLine(execution: ExecutionRecord): string {
    const t = useConsoleMessages();
    const { moment } = useFormat();
    return fill(t.execution.line, {
        definition: concept(execution.definition),
        version: version(execution.definition) ?? '',
        status: (t.status[execution.status] ?? execution.status).toLowerCase(),
        when: moment(execution.activated ?? execution.created),
    });
}

/** The crumbs of a page under an execution: Executions, the execution, and the page itself. */
export function executionCrumbs(uid: string, page?: 'history' | 'records'): FrameCrumb[] {
    const execution = { title: short(uid) };
    const executions = { nav: 'executions' as const, href: '/executions' };
    return page ? [executions, { ...execution, href: `/executions/${uid}` }, { nav: page }] : [executions, execution];
}

/** The banner of an execution's page: what is overdue and what failed, the execution's own failure first. */
export function AlarmBanner({ alarms }: Readonly<{ alarms: readonly Alarm[] }>) {
    const t = useConsoleMessages().execution;
    const { shortTime } = useFormat();
    if (alarms.length === 0) return null;
    return (
        <div className="flex flex-col gap-3">
            {alarms.map((alarm, index) => {
                const key = `${alarm.kind}-${index}`;
                if (alarm.kind === 'executionFailed') {
                    return (
                        <Alert key={key} variant="destructive">
                            <AlertTriangleIcon aria-hidden="true" />
                            <AlertTitle>{t.executionFailed}</AlertTitle>
                        </Alert>
                    );
                }
                if (alarm.kind === 'failed') {
                    return (
                        <Alert key={key} variant="destructive">
                            <AlertTriangleIcon aria-hidden="true" />
                            <AlertTitle>{fill(t.failed, { item: alarm.item, number: alarm.number })}</AlertTitle>
                        </Alert>
                    );
                }
                if (alarm.kind === 'documentWaits') {
                    return (
                        <Alert key={key}>
                            <AlertTriangleIcon aria-hidden="true" />
                            <AlertTitle>
                                {alarm.item !== null && alarm.number !== null
                                    ? fill(t.documentWaits, { item: alarm.item, number: alarm.number })
                                    : t.documentWaitsOwn}
                            </AlertTitle>
                            <AlertDescription>{t.documentWaitsLine}</AlertDescription>
                        </Alert>
                    );
                }
                return (
                    <Alert key={key}>
                        <AlertTriangleIcon aria-hidden="true" />
                        <AlertTitle>
                            {fill(t.overdue, { item: alarm.item, number: alarm.number, due: shortTime(alarm.due) })}
                        </AlertTitle>
                        <AlertDescription>
                            {alarm.started ? `${fill(t.overdueStarted, { when: shortTime(alarm.started) })} ` : ''}
                            {t.overdueLine}
                        </AlertDescription>
                    </Alert>
                );
            })}
        </div>
    );
}

/** The table of an execution's events: sequence, time, item, verb, state and source, never an actor or a payload. */
export function HistoryTable({
    rows,
    caption,
    empty,
    paging,
}: Readonly<{
    rows: readonly HistoryEvent[];
    caption: string;
    empty: React.ReactNode;
    paging?: { page: DataTableOpenEndedPage; onPageChange: (page: { index: number; size: PageSize }) => void };
}>) {
    const t = useConsoleMessages();
    const x = t.execution;
    const { time } = useFormat();
    const columns: DataTableColumn<HistoryEvent>[] = [
        {
            id: 'sequence',
            header: x.seq,
            enableSorting: false,
            cell: ({ row }) => <span className="tabular-nums text-muted-foreground">{row.original.sequence}</span>,
        },
        {
            id: 'time',
            header: x.time,
            enableSorting: false,
            meta: { phone: 'under' },
            cell: ({ row }) =>
                row.original.time ? <span className="tabular-nums">{time(row.original.time)}</span> : null,
        },
        {
            id: 'target',
            header: x.item,
            enableSorting: false,
            cell: ({ row }) =>
                row.original.erased ? (
                    <span className="text-muted-foreground">{x.erased}</span>
                ) : row.original.target === 'execution' ? (
                    x.thisExecution
                ) : (
                    <span className="font-mono text-sm">{row.original.target}</span>
                ),
        },
        {
            id: 'verb',
            header: x.verb,
            enableSorting: false,
            meta: { phone: 'under' },
            cell: ({ row }) => row.original.verb ?? row.original.class,
        },
        {
            id: 'state',
            header: x.state,
            enableSorting: false,
            meta: { phone: 'hide' },
            cell: ({ row }) =>
                row.original.state ? (
                    <StatusBadge tone={executionTone(row.original.state)}>
                        {t.status[row.original.state] ?? row.original.state}
                    </StatusBadge>
                ) : null,
        },
        {
            id: 'source',
            header: x.source,
            enableSorting: false,
            meta: { phone: 'hide' },
            cell: ({ row }) =>
                row.original.source ? <StatusBadge tone="neutral">{row.original.source}</StatusBadge> : null,
        },
    ];
    return (
        <DataTable
            caption={caption}
            columns={columns}
            rows={[...rows]}
            rowId={(row) => String(row.sequence)}
            page={paging?.page ?? { index: 0, size: 25, total: Math.min(rows.length, 25) }}
            sorting={[]}
            onPageChange={paging?.onPageChange ?? (() => undefined)}
            onSortingChange={() => undefined}
            empty={empty}
        />
    );
}
