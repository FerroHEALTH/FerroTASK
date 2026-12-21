// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

import { describe, expect, it } from 'vite-plus/test';

import { concept } from './definition';

describe('concept', () => {
    it('drops the namespace and the version', () => {
        expect(concept('org.example::sepsis_screening.v4.1.0')).toBe('sepsis_screening');
    });

    it('keeps a name that carries neither', () => {
        expect(concept('sepsis_screening')).toBe('sepsis_screening');
    });
});
