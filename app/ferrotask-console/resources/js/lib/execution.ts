// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

import type { Tone } from '@ferrohealth/ui';

/** The attention conditions that stop work, drawn in the destructive tone; the rest wait. */
export const STOPPING: ReadonlySet<string> = new Set(['commit_held', 'task_failed']);

/** The tone of an `EXECUTION_STATUS` or a `TASK_STATE` value: done, running, stopped, or neither. */
export function executionTone(state: string): Tone {
    switch (state) {
        case 'completed':
            return 'ok';
        case 'active':
        case 'available':
        case 'underway':
            return 'info';
        case 'suspended':
        case 'abandoned':
            return 'warn';
        case 'failed':
            return 'bad';
        default:
            return 'neutral';
    }
}
