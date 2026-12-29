package org.nestbox.app

import android.app.LocaleManager
import android.content.Context
import android.content.res.Configuration
import android.os.Build
import android.os.LocaleList
import androidx.annotation.RequiresApi
import java.util.Locale

/** The language of Nestbox's own interface. */
enum class AppLanguage { System, Chinese, English }

/**
 * The app language. Android 13 and later store it through LocaleManager (the
 * phone's per-app language); Android 10-12 keep it in the app's preferences
 * and apply it to their contexts through [wrap].
 */
object AppLanguageStore {
    private const val PREFS = "app-settings"
    private const val KEY = "language"

    fun get(context: Context): AppLanguage =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) fromLocaleManager(context)
        else fromPreference(context)

    fun set(context: Context, language: AppLanguage) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            setLocaleManager(context, language)
        } else {
            context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putString(KEY, language.name).apply()
        }
    }

    /**
     * The context's resources in the chosen language on Android 10-12. On
     * Android 13 and later LocaleManager applies the app locale itself.
     */
    fun wrap(context: Context): Context {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) return context
        return localizedContext(context, fromPreference(context))
    }

    /** [context] with its resources in [language]; Follow system leaves it as the phone made it. */
    internal fun localizedContext(context: Context, language: AppLanguage): Context =
        overrides(language)?.let { context.createConfigurationContext(it) } ?: context

    /**
     * Only the locale: a value set here no longer follows the phone, so a
     * copy of the whole configuration would keep the rotation, dark mode and
     * text size of the moment the context was made. Null: Follow system.
     */
    internal fun overrides(language: AppLanguage): Configuration? {
        val locale = when (language) {
            AppLanguage.System -> return null
            AppLanguage.Chinese -> Locale.SIMPLIFIED_CHINESE
            AppLanguage.English -> Locale.ENGLISH
        }
        return Configuration().apply { setLocale(locale) }
    }

    private fun fromPreference(context: Context): AppLanguage {
        val value = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getString(KEY, null)
        return runCatching { AppLanguage.valueOf(value.orEmpty()) }.getOrDefault(AppLanguage.System)
    }

    @RequiresApi(Build.VERSION_CODES.TIRAMISU)
    private fun fromLocaleManager(context: Context): AppLanguage {
        val chosen = context.getSystemService(LocaleManager::class.java).applicationLocales
        val locale = chosen.takeIf { !it.isEmpty }?.get(0) ?: return AppLanguage.System
        return when (locale.language) {
            "zh" -> AppLanguage.Chinese
            "en" -> AppLanguage.English
            else -> AppLanguage.System
        }
    }

    @RequiresApi(Build.VERSION_CODES.TIRAMISU)
    private fun setLocaleManager(context: Context, language: AppLanguage) {
        val locales = when (language) {
            AppLanguage.System -> LocaleList.getEmptyLocaleList()
            AppLanguage.Chinese -> LocaleList(Locale.SIMPLIFIED_CHINESE)
            AppLanguage.English -> LocaleList(Locale.ENGLISH)
        }
        context.getSystemService(LocaleManager::class.java).applicationLocales = locales
    }
}
