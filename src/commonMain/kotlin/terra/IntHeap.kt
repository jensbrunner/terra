package terra

/** Small build-time integer heap with caller-defined deterministic ordering. */
internal class IntHeap(capacity: Int, private val before: (Int, Int) -> Boolean) {
    private val values = IntArray(capacity)
    private var size = 0

    fun isNotEmpty() = size > 0

    fun clear() { size = 0 }

    fun add(value: Int) {
        var child = size++
        while (child > 0) {
            val parent = (child - 1) / 2
            val parentValue = values[parent]
            if (!before(value, parentValue)) break
            values[child] = parentValue
            child = parent
        }
        values[child] = value
    }

    fun removeMin(): Int {
        check(size > 0)
        val minimum = values[0]
        val last = values[--size]
        if (size == 0) return minimum
        var parent = 0
        while (true) {
            val left = parent * 2 + 1
            if (left >= size) break
            val right = left + 1
            val child = if (right < size && before(values[right], values[left])) right else left
            if (!before(values[child], last)) break
            values[parent] = values[child]
            parent = child
        }
        values[parent] = last
        return minimum
    }
}
