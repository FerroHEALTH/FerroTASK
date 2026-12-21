// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

import { buttonVariants, CopyButton, PageHeader, StatusBadge, useFormat } from '@ferrohealth/ui';
import { Head, Link } from '@inertiajs/react';

import { AlarmBanner, executionCrumbs, HistoryTable, useExecutionLine } from '@/components/ExecutionParts';
import { FailureNote } from '@/components/FailureNote';
import { useConsoleMessages } from '@/lang';
import { short } from '@/lib/definition';
import { executionTone } from '@/lib/execution';
import { fill } from '@/lib/format';
import type { FrameProps } from '@/types/global';
import type { ExecutionPage, ExecutionRecord } from '@/types/view';

/** The item states the page names, each a colour and a word (WCAG 2.2 SC 1.4.1). */
const LEGEND = ['completed', 'underway', 'available', 'failed', 'planned'] as const;

/** The execution's header, banner and status line. */
function Heading({ execution }: Readonly<{ execution: ExecutionRecord }>) {
    const t = useConsoleMessages();
    const x = t.execution;
    const { moment } = useFormat();
    const line = useExecutionLine(execution);
    const times = [
        execution.activated ? fill(x.activated, { when: moment(execution.activated) }) : null,
        execution.origin ? fill(x.origin, { when: moment(execution.origin) }) : null,
        execution.ended ? fill(x.ended, { when: moment(execution.ended) }) : null,
    ].filter((part) => part !== null);
    return (
        <>
            <PageHeader
                title={short(execution.uid)}
                description={line}
                primary={
                    <Link href={`/executions/${execution.uid}/records`} className={buttonVariants()}>
                        {x.records}
                    </Link>
                }
                secondary={<CopyButton text={execution.uid} label={x.copyUid} iconOnly />}
            />
            <AlarmBanner alarms={execution.alarms} />
            <div className="flex flex-wrap items-center gap-x-4 gap-y-2 text-sm text-muted-foreground">
                <StatusBadge tone={executionTone(execution.status)}>
                    {t.status[execution.status] ?? execution.status}
                </StatusBadge>
                {times.length > 0 ? <span>{times.join(' · ')}</span> : null}
                <ul aria-label={x.legend} className="flex flex-wrap items-center gap-2 sm:ms-auto">
                    {LEGEND.map((state) => (
                        <li key={state}>
                            <StatusBadge tone={executionTone(state)}>{t.status[state] ?? state}</StatusBadge>
                        </li>
                    ))}
                </ul>
            </div>
        </>
    );
}

/** One execution: its banner for what is overdue or failed, its state and its first events. */
export default function Show({ page }: Readonly<{ page: ExecutionPage }>) {
    const t = useConsoleMessages();
    const x = t.execution;
    const execution = page.execution.state === 'read' ? page.execution.value : null;
    const history = page.history.state === 'read' ? page.history.value : null;
    return (
        <>
            <Head title={execution ? short(execution.uid) : t.executions.title} />
            <div className="flex flex-col gap-6">
                {execution ? (
                    <Heading execution={execution} />
                ) : page.execution.state === 'failed' ? (
                    <FailureNote failure={page.execution.failure} />
                ) : null}
                <section aria-labelledby="history" className="flex flex-col gap-3">
                    <div className="flex flex-wrap items-baseline justify-between gap-2">
                        <h2 id="history" className="text-lg font-semibold">
                            {x.history}
                        </h2>
                        {history?.more && execution ? (
                            <Link
                                href={`/executions/${execution.uid}/history`}
                                className={buttonVariants({ variant: 'outline', size: 'sm' })}
                            >
                                {x.historyAll}
                            </Link>
                        ) : null}
                    </div>
                    {history ? (
                        <HistoryTable
                            rows={history.rows}
                            caption={fill(x.historyLine, { count: history.rows.length })}
                            empty={<p className="text-sm text-muted-foreground">{x.noEvents}</p>}
                        />
                    ) : page.history.state === 'failed' ? (
                        <FailureNote failure={page.history.failure} />
                    ) : null}
                </section>
            </div>
        </>
    );
}

Show.layout = ({ page }: Readonly<{ page: ExecutionPage }>): FrameProps => ({
    crumbs:
        page.execution.state === 'read'
            ? executionCrumbs(page.execution.value.uid)
            : [{ nav: 'executions', href: '/executions' }],
});
