package dev.herdr.mobile

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Home
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.outlined.Home
import androidx.compose.material.icons.outlined.Settings
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ShortNavigationBar
import androidx.compose.material3.ShortNavigationBarDefaults
import androidx.compose.material3.ShortNavigationBarItem
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.unit.dp
import androidx.core.view.WindowCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import androidx.navigation.NavDestination.Companion.hasRoute
import androidx.navigation.NavDestination.Companion.hierarchy
import androidx.navigation.compose.NavHost
import androidx.navigation.compose.composable
import androidx.navigation.compose.currentBackStackEntryAsState
import androidx.navigation.compose.rememberNavController
import androidx.navigation.toRoute
import dev.herdr.mobile.core.designsystem.CandleGlow
import dev.herdr.mobile.core.designsystem.ChipFlightOverlay
import dev.herdr.mobile.core.designsystem.ChipFlights
import dev.herdr.mobile.core.designsystem.LocalChipFlights
import dev.herdr.mobile.core.designsystem.HerdrMobileTheme
import dev.herdr.mobile.core.designsystem.HerdrTheme
import dev.herdr.mobile.core.designsystem.LinkTone
import dev.herdr.mobile.feature.home.HomeScreen
import dev.herdr.mobile.feature.home.HomeViewModel
import dev.herdr.mobile.core.model.ConnectionState
import dev.herdr.mobile.feature.settings.SettingsScreen
import dev.herdr.mobile.feature.settings.SettingsViewModel
import dev.herdr.mobile.feature.terminal.TerminalScreen
import dev.herdr.mobile.feature.terminal.TerminalViewModel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.serialization.Serializable

@Serializable
private data object HomeRoute

@Serializable
private data object SettingsRoute

@Serializable
private data class TerminalRoute(val workspaceId: String? = null, val tabId: String? = null, val paneId: String? = null)

private const val DEEP_LINK_STATE = "handled_deep_link"
private const val UI_PREFS = "herdr_ui"
private const val KEY_NOTIFICATION_ASKED = "notification_permission_asked"

class MainActivity : ComponentActivity() {

    /**
     * Deep-link target from a notification tap. Mutable so onNewIntent (app
     * already alive, singleTask) can update it — onCreate-only reading drops
     * every notification tapped while the app runs.
     */
    private val deepLinkTarget = MutableStateFlow<TerminalRoute?>(null)

    /**
     * The deep link this activity already applied. Saved across recreation so a
     * configuration change does not re-navigate, while a new notification tap
     * (different route) still wins.
     */
    private var lastHandledDeepLink: TerminalRoute? = null

    private val notificationPermission =
        registerForActivityResult(ActivityResultContracts.RequestPermission()) { _ ->
            // Granted or not, the relay no-ops safely; no retry nag here.
        }

    private fun encodeRoute(route: TerminalRoute?): String? =
        route?.let { listOf(it.workspaceId, it.tabId, it.paneId).joinToString("|") { id -> id ?: "" } }

    private fun decodeRoute(raw: String?): TerminalRoute? {
        if (raw == null) return null
        val parts = raw.split('|')
        if (parts.size != 3) return null
        return TerminalRoute(
            workspaceId = parts[0].ifBlank { null },
            tabId = parts[1].ifBlank { null },
            paneId = parts[2].ifBlank { null },
        )
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putString(DEEP_LINK_STATE, encodeRoute(lastHandledDeepLink))
    }

    private fun NotificationDeepLink.Target.toRoute(): TerminalRoute =
        TerminalRoute(workspaceId, tabId, paneId)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        // A configuration change re-delivers the original intent. Reapplying
        // its deep link yanked the user back into the notification's pane
        // after they navigated away; the nav back stack already restores the
        // real route. Likewise, do not re-prompt for notifications on every
        // recreation after a denial.
        val restoring = savedInstanceState != null
        // POST_NOTIFICATIONS defaults to denied on API 33+; without this every
        // relay notification is silently dropped while the user believes done /
        // blocked / failed alerts are enabled. Ask once per install.
        // Skipped on notification-tap landings: the prompt would cover the
        // deep-link target the user explicitly asked to see (grant state is
        // also surfaced in Settings with a system link).
        val handoff = NotificationDeepLink.consume()
        val uiPrefs = getSharedPreferences(UI_PREFS, MODE_PRIVATE)
        if (!restoring && handoff == null &&
            Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) !=
                PackageManager.PERMISSION_GRANTED &&
            !uiPrefs.getBoolean(KEY_NOTIFICATION_ASKED, false)
        ) {
            // Record before launching: a denial otherwise asks again on every
            // process restart, which Android eventually suppresses silently.
            uiPrefs.edit().putBoolean(KEY_NOTIFICATION_ASKED, true).apply()
            notificationPermission.launch(Manifest.permission.POST_NOTIFICATIONS)
        }
        val container = (application as HerdrApp).container
        deepLinkTarget.value = handoff?.toRoute()
        setContent {
            val settings by container.settingsRepository.settings.collectAsStateWithLifecycle()
            val deepLink by deepLinkTarget.collectAsStateWithLifecycle()
            HerdrMobileTheme(themeMode = settings.themeMode, dynamicColor = settings.dynamicColor) {
                SystemBarAppearance()
                AppNav(
                    container = container,
                    startTerminal = deepLink,
                    onDeepLinkConsumed = { deepLinkTarget.value = null },
                )
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        // Notification deep link: the non-exported proxy published a one-shot
        // target; never read terminal extras from this exported activity.
        NotificationDeepLink.consume()?.let {
            val route = it.toRoute()
            lastHandledDeepLink = route
            deepLinkTarget.value = route
        }
    }
}

/**
 * enableEdgeToEdge() picks the status/navigation icon appearance from the
 * system dark setting. The app can override that with ThemeMode.DARK or
 * MIDNIGHT while the system is light, so reapply it from the resolved theme.
 */
@Composable
private fun SystemBarAppearance() {
    val view = LocalView.current
    val dark = HerdrTheme.dark
    SideEffect {
        val window = (view.context as? Activity)?.window ?: return@SideEffect
        WindowCompat.getInsetsController(window, view).apply {
            isAppearanceLightStatusBars = !dark
            isAppearanceLightNavigationBars = !dark
        }
    }
}

/** Above and below the 64dp short bar: 64 + 2 × 8 = 80dp (+25%), insets excluded. */
private val BottomBarExtraPadding = 8.dp

/** Home's depth on the Z axis while Terminal is on top: it grows as it leaves. */
private const val HomeDepth = 1.06f

/** Terminal's depth on the way back to Home: it sinks as it leaves. */
private const val TerminalDepth = 0.94f

@OptIn(androidx.compose.material3.ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun AppNav(
    container: AppContainer,
    startTerminal: TerminalRoute?,
    onDeepLinkConsumed: () -> Unit,
) {
    val nav = rememberNavController()
    val backStack by nav.currentBackStackEntryAsState()
    val destination = backStack?.destination
    val clientState by container.client.state.collectAsStateWithLifecycle()

    // A deep link arriving while the app runs (notification tap on a live
    // singleTask activity) navigates immediately; the start destination only
    // covers cold starts.
    LaunchedEffect(startTerminal) {
        if (startTerminal != null) {
            nav.navigate(startTerminal) {
                popUpTo(HomeRoute) { inclusive = false }
                launchSingleTop = true
            }
            onDeepLinkConsumed()
        }
    }

    // Terminal is a working context, not a permanent bottom-nav destination; the bar only
    // shows Home and Settings, and Terminal hides it to give the grid every pixel.
    // The official nav bar uses filled icons for the active destination and
    // outlined icons for inactive ones; the selected label alone is shown.
    val homeSelected = destination?.hierarchy?.any { it.hasRoute(HomeRoute::class) } == true
    val settingsSelected = destination?.hierarchy?.any { it.hasRoute(SettingsRoute::class) } == true
    val terminalSelected = destination?.hierarchy?.any { it.hasRoute(TerminalRoute::class) } == true
    val showBar = homeSelected || settingsSelected
    // D's light is connection chrome, not a permanent background. It spans the
    // status bar because the app is edge-to-edge and the Scaffold content
    // layer sits behind the safe-inset padding.
    val glowTone = when {
        !(homeSelected || terminalSelected) -> LinkTone.NONE
        clientState.connection == ConnectionState.FAILED -> LinkTone.ERROR
        clientState.connection == ConnectionState.CONNECTING && clientState.error != null ->
            LinkTone.ERROR
        clientState.stale -> LinkTone.WARNING
        clientState.connection == ConnectionState.CONNECTING ||
            clientState.connection == ConnectionState.RECONNECTING -> LinkTone.BUSY
        else -> LinkTone.NONE
    }
    val motion = MaterialTheme.motionScheme
    // Hands the tapped Home chip's bounds to the Terminal tab rail, which
    // flies it into the selection pill (ChipFlightOverlay).
    val chipFlights = remember { ChipFlights() }
    // Back before a chip landed: drop the copy so Home's chip shows again.
    LaunchedEffect(homeSelected) {
        if (homeSelected) chipFlights.abort()
    }
    Scaffold(
        modifier = Modifier.fillMaxSize(),
        bottomBar = {
            // The bar slides away with Home instead of vanishing on the first
            // frame of a Terminal open.
            AnimatedVisibility(
                visible = showBar,
                // Offset and alpha only: a height animation changed Home's
                // content padding, and so re-measured the list, every frame.
                enter = slideInVertically(motion.defaultSpatialSpec()) { it } +
                    fadeIn(motion.defaultEffectsSpec()),
                exit = slideOutVertically(motion.defaultSpatialSpec()) { it } +
                    fadeOut(motion.fastEffectsSpec()),
            ) {
                // Short bar on the page colour with one hairline: the bar is a
                // shelf, not a second tinted band under the content. Both
                // destinations always show their label, so the bar no longer
                // changes shape when the selection moves.
                // The default 64dp short bar read as cramped: the shelf is 80dp
                // (+25%, M3's NavigationBar height). The items top-anchor their
                // content, so the extra 16dp is split above and below the bar
                // rather than stretching it; the 64dp item targets are kept.
                // The system-bar inset is applied around all of it.
                Column(
                    modifier = Modifier
                        .background(MaterialTheme.colorScheme.background)
                        .windowInsetsPadding(ShortNavigationBarDefaults.windowInsets),
                ) {
                    HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
                    ShortNavigationBar(
                        containerColor = MaterialTheme.colorScheme.background,
                        windowInsets = WindowInsets(0, 0, 0, 0),
                        modifier = Modifier.padding(vertical = BottomBarExtraPadding),
                    ) {
                        ShortNavigationBarItem(
                            selected = homeSelected,
                            onClick = {
                                nav.navigate(HomeRoute) {
                                    popUpTo(HomeRoute) { inclusive = false }
                                    launchSingleTop = true
                                }
                            },
                            icon = {
                                Icon(
                                    imageVector = if (homeSelected) {
                                        Icons.Filled.Home
                                    } else {
                                        Icons.Outlined.Home
                                    },
                                    contentDescription = null,
                                )
                            },
                            label = { Text("Home") },
                        )
                        ShortNavigationBarItem(
                            selected = settingsSelected,
                            onClick = {
                                nav.navigate(SettingsRoute) {
                                    popUpTo(HomeRoute) { inclusive = false }
                                    launchSingleTop = true
                                }
                            },
                            icon = {
                                Icon(
                                    imageVector = if (settingsSelected) {
                                        Icons.Filled.Settings
                                    } else {
                                        Icons.Outlined.Settings
                                    },
                                    contentDescription = null,
                                )
                            },
                            label = { Text("Settings") },
                        )
                    }
                }
            }
        },
    ) { padding ->
        Box(modifier = Modifier.fillMaxSize()) {
            CandleGlow(
                tone = glowTone,
                modifier = Modifier
                    .fillMaxWidth()
                    .height(280.dp)
                    .align(Alignment.TopCenter),
            )
            // Static start: routing ALL links (cold start included) through the
            // LaunchedEffect above. Tying startDestination to the link (startTerminal
            // ?: HomeRoute) resets the NavHost every time the link changes — the
            // navigate-then-snap-back-to-Home bug. Cold start works identically:
            // onCreate sets the value before first composition, the effect fires
            // once and navigates.
            // Home -> Terminal: Home recedes toward the viewer and fades while
            // the tapped chip flies into the tab rail; the terminal fades in
            // unscaled so the chip's landing spot holds still. Back reverses
            // the depth. Home <-> Settings are peers: a quick fade through.
            // All on the expressive motion scheme's springs.
            val spatial = motion.defaultSpatialSpec<Float>()
            val effects = motion.defaultEffectsSpec<Float>()
            val fast = motion.fastEffectsSpec<Float>()
            CompositionLocalProvider(LocalChipFlights provides chipFlights) {
                NavHost(
                    navController = nav,
                    startDestination = HomeRoute,
                    enterTransition = {
                        val fromTerminal = initialState.destination.hasRoute(TerminalRoute::class)
                        val toTerminal = targetState.destination.hasRoute(TerminalRoute::class)
                        // Terminal -> Terminal (a notification while one is
                        // open) is a plain fade, not a trip through Home.
                        if (fromTerminal && !toTerminal) {
                            fadeIn(effects) + scaleIn(spatial, initialScale = HomeDepth)
                        } else {
                            fadeIn(effects)
                        }
                    },
                    exitTransition = {
                        val fromTerminal = initialState.destination.hasRoute(TerminalRoute::class)
                        val toTerminal = targetState.destination.hasRoute(TerminalRoute::class)
                        when {
                            fromTerminal && toTerminal -> fadeOut(fast)
                            toTerminal -> fadeOut(fast) + scaleOut(spatial, targetScale = HomeDepth)
                            fromTerminal -> fadeOut(fast) + scaleOut(spatial, targetScale = TerminalDepth)
                            else -> fadeOut(fast)
                        }
                    },
                    popEnterTransition = {
                        if (initialState.destination.hasRoute(TerminalRoute::class)) {
                            fadeIn(effects) + scaleIn(spatial, initialScale = HomeDepth)
                        } else {
                            fadeIn(effects)
                        }
                    },
                    popExitTransition = {
                        if (initialState.destination.hasRoute(TerminalRoute::class)) {
                            fadeOut(fast) + scaleOut(spatial, targetScale = TerminalDepth)
                        } else {
                            fadeOut(fast)
                        }
                    },
                ) {
                    composable<HomeRoute> {
                        val vm: HomeViewModel = viewModel(
                            factory = HomeViewModel.Factory(container.client, container.backendChoice),
                        )
                        HomeScreen(
                            viewModel = vm,
                            onOpenWorkspace = { workspaceId, tabId ->
                                nav.navigate(TerminalRoute(workspaceId, tabId))
                            },
                            onOpenTab = { workspaceId, tabId ->
                                nav.navigate(TerminalRoute(workspaceId, tabId))
                            },
                            modifier = Modifier.padding(padding),
                        )
                    }
                    composable<SettingsRoute> {
                        val vm: SettingsViewModel = viewModel(
                            factory = SettingsViewModel.Factory(
                                container.settingsRepository,
                                object : dev.herdr.mobile.feature.settings.DaemonUpdates {
                                    override suspend fun status() = container.client.daemonUpdateStatus()
                                    override suspend fun run() = container.client.runDaemonUpdate()
                                },
                            ),
                        )
                        SettingsScreen(viewModel = vm, modifier = Modifier.padding(padding))
                    }
                    composable<TerminalRoute> { entry ->
                        val route = entry.toRoute<TerminalRoute>()
                        // Key the ViewModel on the target so switching panes gets a fresh attachment.
                        val key = "${route.workspaceId}/${route.tabId}/${route.paneId}"
                        val vm: TerminalViewModel = viewModel(
                            key = key,
                            factory = remember(route.workspaceId, route.tabId, route.paneId) {
                                TerminalViewModel.Factory(
                                    container.client,
                                    route.workspaceId,
                                    route.tabId,
                                    route.paneId,
                                    container.settingsRepository.settings,
                                    container::persistFontSize,
                                )
                            },
                        )
                        TerminalScreen(
                            viewModel = vm,
                            onNavigateHome = {
                                nav.navigate(HomeRoute) {
                                    popUpTo(HomeRoute) { inclusive = true }
                                    launchSingleTop = true
                                }
                            },
                        )
                    }
                }
            }
            // Above the NavHost: the screens' fades must not touch the copy.
            ChipFlightOverlay(chipFlights)
        }
    }
}
