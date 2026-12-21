// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

import { ErrorState } from '@ferrohealth/ui';
import { router } from '@inertiajs/react';

import { useConsoleMessages } from '@/lang';
import { fill } from '@/lib/format';
import type { Failure } from '@/types/view';

/** A read of the gateway that failed, in words, with its status and code where the gateway sent them. */
export function FailureNote({ failure }: Readonly<{ failure: Failure }>) {
    const t = useConsoleMessages().failure;
    const detail = [
        failure.status === null ? null : fill(t.status ?? '', { status: failure.status }),
        failure.code === null ? null : fill(t.code ?? '', { code: failure.code }),
    ]
        .filter((part) => part !== null)
        .join(', ');
    return (
        <ErrorState
            status={failure.status ?? undefined}
            title={t[failure.kind] ?? ''}
            description={detail || undefined}
            onRetry={() => router.reload()}
        />
    );
}
