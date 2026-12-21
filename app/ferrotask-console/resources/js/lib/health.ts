// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

import type { Tone } from '@ferrohealth/ui';

import type { Health } from '@/types/view';

/** The tone a state is drawn in: only a problem is coloured. */
export function toneOf(health: Health): Tone {
    switch (health) {
        case 'reachable':
            return 'ok';
        case 'degraded':
            return 'warn';
        case 'unreachable':
            return 'bad';
        case 'notProbed':
        case 'excluded':
            return 'neutral';
    }
}
