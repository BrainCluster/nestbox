package org.nestbox.app

import android.content.Context
import androidx.annotation.StringRes

/** A message kept as a string resource and its format arguments until a Context resolves it. */
data class UiText(@StringRes val id: Int, val args: List<Any> = emptyList())

/**
 * Items joined when a message is resolved, with the language's separator and
 * its [conjunction] (`%1$s and %2$s` or `%1$s or %2$s`). Items may be strings
 * or [UiText]s.
 */
data class UiList(val items: List<Any>, @StringRes val conjunction: Int)

private fun Context.resolve(arg: Any): Any = when (arg) {
    is UiText -> getString(arg)
    is UiList -> getString(arg)
    else -> arg
}

/** Resolves [text], including any [UiText] or [UiList] arguments nested in it. */
fun Context.getString(text: UiText): String =
    getString(text.id, *text.args.map { resolve(it) }.toTypedArray())

/** Joins [list] in the language of this context's resources. */
fun Context.getString(list: UiList): String {
    val items = list.items.map { resolve(it).toString() }
    if (items.isEmpty()) return ""
    if (items.size == 1) return items[0]
    val head = items.dropLast(1).joinToString(getString(R.string.list_separator))
    return getString(list.conjunction, head, items.last())
}
