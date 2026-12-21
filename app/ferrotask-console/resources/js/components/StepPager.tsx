// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

import { Button, buttonVariants } from '@ferrohealth/ui';
import { Link } from '@inertiajs/react';
import { ChevronLeftIcon, ChevronRightIcon } from 'lucide-react';

import { useConsoleMessages } from '@/lang';
import { fill } from '@/lib/format';

/**
 * The foot of a list the server pages by a continuation, whose total it does not report: the page
 * number and a step back and forward, each a link while there is a page there.
 */
export function StepPager({
    page,
    previous,
    next,
}: Readonly<{ page: number; previous: string | null; next: string | null }>) {
    const t = useConsoleMessages().executions;
    const step = (href: string | null, label: string, icon: React.ReactNode) =>
        href === null ? (
            <Button variant="outline" size="icon-sm" aria-label={label} disabled>
                {icon}
            </Button>
        ) : (
            <Link
                href={href}
                aria-label={label}
                preserveScroll
                className={buttonVariants({ variant: 'outline', size: 'icon-sm' })}
            >
                {icon}
            </Link>
        );
    if (previous === null && next === null) return null;
    return (
        <nav aria-label={fill(t.page, { page })} className="flex items-center justify-end gap-4 px-2">
            <p className="text-sm font-medium tabular-nums">{fill(t.page, { page })}</p>
            <div className="flex items-center gap-2">
                {step(previous, t.previous, <ChevronLeftIcon aria-hidden="true" />)}
                {step(next, t.next, <ChevronRightIcon aria-hidden="true" />)}
            </div>
        </nav>
    );
}
