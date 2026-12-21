// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

import { describe, expect, it } from 'vite-plus/test';

import { concept, short, version } from './definition';

describe('concept', () => {
    it('drops the namespace and the version', () => {
        expect(concept('org.example::sepsis_screening.v4.1.0')).toBe('sepsis_screening');
    });

    it('keeps a name that carries neither', () => {
        expect(concept('sepsis_screening')).toBe('sepsis_screening');
    });
});

describe('version', () => {
    it('reads the version a definition id ends in', () => {
        expect(version('org.example::sepsis_screening.v4.1.0')).toBe('4.1.0');
    });

    it('is null for an id without one', () => {
        expect(version('sepsis_screening')).toBeNull();
    });
});

describe('short', () => {
    it('keeps the first eight characters of a uid', () => {
        expect(short('4f2a91c0-6b1e-4d3a-9f7e-2c8d5b1a0e11')).toBe('4f2a91c0');
    });
});
