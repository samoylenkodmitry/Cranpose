package dev.cranpose.gradle

import org.w3c.dom.Document
import org.w3c.dom.Element
import javax.xml.XMLConstants
import javax.xml.namespace.QName

private fun Element.children(): List<Element> =
    (0 until childNodes.length).mapNotNull { childNodes.item(it) as? Element }

// Intent category and data constraints matter. XML indentation and namespace prefixes do not.
private data class Query(
    val tag: String,
    val attributes: Map<QName, String>,
    val children: Set<Query>,
)

private fun Element.query(): Query {
    val fields = buildMap {
        for (index in 0 until attributes.length) {
            val field = attributes.item(index)
            if (field.namespaceURI != XMLConstants.XMLNS_ATTRIBUTE_NS_URI) {
                put(QName(field.namespaceURI, field.localName), field.nodeValue)
            }
        }
    }
    return Query(tagName, fields, children().mapTo(mutableSetOf()) { it.query() })
}

internal fun Document.mergeServiceQueries(fragment: Document) {
    val entries = fragment.documentElement.children()
        .filter { it.tagName == "queries" }
        .flatMap { it.children() }
    if (entries.isEmpty()) return

    val groups = documentElement.children().filter { it.tagName == "queries" }
    val destination = groups.firstOrNull() ?: createElement("queries").also {
        documentElement.insertBefore(it, documentElement.firstChild)
    }
    val present = groups.flatMap { it.children() }.mapTo(mutableSetOf()) { it.query() }
    for (entry in entries) {
        if (present.add(entry.query())) {
            destination.appendChild(importNode(entry, true))
        }
    }
}
