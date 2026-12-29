package org.nestbox.app

import android.content.Context
import androidx.annotation.StringRes

/** A message kept as a string resource and its format arguments until a Context resolves it. */
data class UiText(@StringRes val id: Int, val args: List<Any> = emptyList())

/** Resolves [text], including any [UiText] arguments nested in it. */
fun Context.getString(text: UiText): String =
    getString(text.id, *text.args.map { if (it is UiText) getString(it) else it }.toTypedArray())
