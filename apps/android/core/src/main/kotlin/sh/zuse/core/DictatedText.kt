package sh.zuse.core

/**
 * What has been said so far, pieced together from what a speech recognizer reports: guesses at the
 * sentence being spoken, each replacing the last, until it settles and the next begins.
 */
class DictatedText {
    private var settled = ""
    private var guess = ""
    private var last = ""

    val text: String
        get() = join(settled, guess)

    /**
     * [closing] marks a recognizer's last word, which can repeat the sentence it just settled, or
     * everything.
     */
    fun hear(heard: String, settled: Boolean, closing: Boolean = false) {
        val words = heard.trim()
        if (closing && guess.isEmpty() && (words == last || words.isEmpty())) return
        if (closing && this.settled.isNotEmpty() && words.startsWith(this.settled)) this.settled = ""
        else if (startsOver(words)) settle(guess)
        guess = words
        if (settled || closing) settle(words)
    }

    /** Adds it to something already written. */
    fun appended(text: String): String = join(text, this.text)

    private fun settle(sentence: String) {
        settled = join(settled, sentence)
        last = sentence
        guess = ""
    }

    /** Some recognizers go on to the next sentence without saying the last one had settled. */
    private fun startsOver(heard: String): Boolean {
        fun firstWord(text: String) = text.split(Regex("[^\\p{L}\\p{N}]+")).firstOrNull { it.isNotEmpty() }
        return heard.isNotEmpty() &&
            heard.length * 2 < guess.length &&
            firstWord(heard)?.lowercase() != firstWord(guess)?.lowercase()
    }

    private companion object {
        fun join(first: String, second: String): String {
            if (first.isEmpty() || second.isEmpty()) return first + second
            return if (first.last().isWhitespace()) first + second else "$first $second"
        }
    }
}
