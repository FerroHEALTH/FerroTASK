// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

import { describe, expect, it } from 'vite-plus/test';

import { concept, definitionHref, lifecycleTone, short, version } from './definition';

describe('concept', () => {
    it('drops the namespace and the version', () => {
        expect(concept('org.example::sepsis_screening.v4.1.0')).toBe('sepsis_screening');
    });

    it('keeps a name that carries neither', () => {
        expect(concept('sepsis_screening')).toBe('sepsis_screening');
    });

    it('drops a Task Planning class and a version modifier', () => {
        expect(concept('org.example::openEHR-PROC-WORK_PLAN.sepsis_screening.v4.2.0-rc.1')).toBe('sepsis_screening');
    });
});

describe('version', () => {
    it('reads the version a definition id ends in', () => {
        expect(version('org.example::sepsis_screening.v4.1.0')).toBe('4.1.0');
    });

    it('keeps the modifier of a version', () => {
        expect(version('org.example::qsofa.v1.1.0-beta.2')).toBe('1.1.0-beta.2');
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

describe('lifecycleTone', () => {
    it('draws each lifecycle state in a tone of its own meaning', () => {
        expect(lifecycleTone('published')).toBe('ok');
        expect(lifecycleTone('release_candidate')).toBe('info');
        expect(lifecycleTone('deprecated')).toBe('warn');
        expect(lifecycleTone('rejected')).toBe('bad');
        expect(lifecycleTone('development')).toBe('neutral');
    });
});

describe('definitionHref', () => {
    it('addresses the Overview with no tab and every other tab by its name', () => {
        const id = 'org.example::qsofa.v2.0.0';
        expect(definitionHref(id)).toBe('/definition/org.example::qsofa.v2.0.0');
        expect(definitionHref(id, 'automation')).toBe('/definition/org.example::qsofa.v2.0.0/automation');
    });
});
