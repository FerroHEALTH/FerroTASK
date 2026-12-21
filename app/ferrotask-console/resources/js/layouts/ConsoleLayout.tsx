// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

import {
    AppShell,
    LinkProvider,
    useSessionWatch,
    type CommandSection,
    type LinkProps,
    type NavGroup,
    toast,
} from '@ferrohealth/ui';
import { Link, router, usePage } from '@inertiajs/react';
import {
    Building2Icon,
    FileCodeIcon,
    FileCogIcon,
    FileJsonIcon,
    HistoryIcon,
    KeyRoundIcon,
    LayoutGridIcon,
    LifeBuoyIcon,
    NetworkIcon,
    PlugIcon,
    ScrollTextIcon,
    ServerIcon,
    SettingsIcon,
    ShieldAlertIcon,
    ShieldCheckIcon,
    SlidersHorizontalIcon,
    TerminalIcon,
} from 'lucide-react';
import { useEffect, type ReactNode } from 'react';

import { languages, useConsoleMessages } from '@/lang';
import { product, siblings } from '@/lib/brand';
import { changeLanguage, isSignedIn, signOut } from '@/lib/session';
import { generalShortcuts, goToKeys } from '@/lib/shortcuts';
import type { FrameCrumb } from '@/types/global';

/** An Inertia visit for every link the shell draws. Prefetch stays off. */
function InertiaLink(props: Readonly<LinkProps>) {
    return <Link {...props} />;
}

/** Whether `href` is the page `url` shows, or a page under it. */
export function within(url: string, href: string): boolean {
    const path = url.split('?')[0] ?? url;
    return href === '/' ? path === '/' : path === href || path.startsWith(`${href}/`);
}

/** The sidebar of the canvas's FerroTASK navigation, each page listed once it is built. */
function useNav(url: string): NavGroup[] {
    const t = useConsoleMessages().nav;
    return [
        {
            label: t.overview,
            items: [
                {
                    title: t.overview,
                    href: '/',
                    icon: <LayoutGridIcon aria-hidden="true" />,
                    isActive: within(url, '/'),
                },
                {
                    title: t.topology,
                    href: '/topology',
                    icon: <NetworkIcon aria-hidden="true" />,
                    isActive: within(url, '/topology'),
                },
                {
                    title: t.integrity,
                    href: '/integrity',
                    icon: <ShieldAlertIcon aria-hidden="true" />,
                    isActive: within(url, '/integrity'),
                },
            ],
        },
        {
            label: t.federation,
            items: [
                {
                    title: t.organisations,
                    href: '/organisations',
                    icon: <Building2Icon aria-hidden="true" />,
                    isActive: within(url, '/organisations'),
                },
                {
                    title: t.allNodes,
                    href: '/nodes',
                    icon: <ServerIcon aria-hidden="true" />,
                    isActive: within(url, '/nodes'),
                },
                {
                    title: t.services,
                    href: '/services',
                    icon: <PlugIcon aria-hidden="true" />,
                    isActive: within(url, '/services'),
                },
                {
                    title: t.consent,
                    href: '/consent',
                    icon: <ShieldCheckIcon aria-hidden="true" />,
                    isActive: within(url, '/consent'),
                },
                {
                    title: t.audit,
                    href: '/audit',
                    icon: <ScrollTextIcon aria-hidden="true" />,
                    isActive: within(url, '/audit'),
                },
            ],
        },
        {
            label: t.queries,
            items: [
                {
                    title: t.queryConsole,
                    href: '/queries/run',
                    icon: <TerminalIcon aria-hidden="true" />,
                    isActive: within(url, '/queries/run'),
                },
                {
                    title: t.queryLog,
                    href: '/queries',
                    icon: <HistoryIcon aria-hidden="true" />,
                    isActive: within(url, '/queries') && !within(url, '/queries/run'),
                },
                {
                    title: t.storedQueries,
                    href: '/stored-queries',
                    icon: <FileCodeIcon aria-hidden="true" />,
                    isActive: within(url, '/stored-queries'),
                },
            ],
        },
        {
            label: t.gateway,
            items: [
                {
                    title: t.configuration,
                    icon: <FileCogIcon aria-hidden="true" />,
                    isActive: within(url, '/revisions') || within(url, '/resources'),
                    defaultOpen: within(url, '/revisions') || within(url, '/resources'),
                    items: [
                        { title: t.revisions, href: '/revisions', isActive: within(url, '/revisions') },
                        { title: t.resources, href: '/resources', isActive: within(url, '/resources') },
                    ],
                },
                {
                    title: t.trust,
                    href: '/trust',
                    icon: <KeyRoundIcon aria-hidden="true" />,
                    isActive: within(url, '/trust'),
                },
                {
                    title: t.selfDescription,
                    href: '/self-description',
                    icon: <FileJsonIcon aria-hidden="true" />,
                    isActive: within(url, '/self-description'),
                },
            ],
        },
    ];
}

/** The ⌘K menu's pages: every sidebar page, Preferences and Help, by its title. */
function useCommands(nav: readonly NavGroup[]): CommandSection[] {
    const t = useConsoleMessages().nav;
    const pages = nav.map((group) => ({
        heading: group.label ?? '',
        entries: group.items.flatMap((item) =>
            item.items
                ? item.items.map((entry) => ({ id: entry.href, title: entry.title, href: entry.href, icon: item.icon }))
                : [{ id: item.href, title: item.title, href: item.href, icon: item.icon }],
        ),
    }));
    return [
        ...pages,
        {
            heading: t.help,
            entries: [
                { id: '/settings', title: t.settings, href: '/settings', icon: <SettingsIcon aria-hidden="true" /> },
                {
                    id: '/preferences',
                    title: t.preferences,
                    href: '/preferences',
                    icon: <SlidersHorizontalIcon aria-hidden="true" />,
                },
                { id: '/help', title: t.help, href: '/help', icon: <LifeBuoyIcon aria-hidden="true" /> },
            ],
        },
    ];
}

/** The console frame around every page of a signed-in operator. */
export function ConsoleLayout({ crumbs = [], children }: Readonly<{ crumbs?: FrameCrumb[]; children: ReactNode }>) {
    const page = usePage();
    const { operator, session, locale, site, preferences, notice } = page.props;
    const t = useConsoleMessages();
    const nav = useNav(page.url);
    useEffect(() => {
        const words = notice ? t.notices[notice] : undefined;
        if (words) toast(words);
    }, [notice, t.notices]);
    useSessionWatch({
        session: session ?? null,
        isSignedIn,
        onEnded: () => window.location.assign('/session-expired'),
    });
    return (
        <LinkProvider link={InertiaLink}>
            <AppShell
                product={product}
                products={siblings(site?.products ?? [])}
                organisation={site?.organisation ?? ''}
                nav={nav}
                links={{
                    settingsHref: '/settings',
                    helpHref: '/help',
                    active: within(page.url, '/settings') ? 'settings' : within(page.url, '/help') ? 'help' : undefined,
                }}
                account={{
                    viewer: operator
                        ? {
                              kind: 'person',
                              user: { name: operator.name ?? t.role, role: t.role },
                              profileHref: site?.profile_url ?? '/preferences',
                              signOut: signOut(),
                          }
                        : { kind: 'visitor', signInHref: '/sign-in' },
                    preferencesHref: '/preferences',
                    languages,
                    language: locale ?? 'en',
                    onLanguageChange: changeLanguage,
                }}
                crumbs={crumbs.map((crumb) => ({
                    href: crumb.href,
                    title: 'nav' in crumb ? t.nav[crumb.nav] : crumb.title,
                }))}
                commands={useCommands(nav)}
                shortcuts={[{ heading: t.shortcuts.general, shortcuts: generalShortcuts(t.shortcuts) }]}
                goTo={goToKeys(t.shortcuts)}
                singleKeyShortcuts={preferences?.singleKeyShortcuts ?? true}
                onNavigate={(href) => router.visit(href)}
            >
                {children}
            </AppShell>
        </LinkProvider>
    );
}
