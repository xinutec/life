package org.xinutec.life

import org.junit.Assert.assertEquals
import org.junit.Test
import java.time.LocalDateTime
import java.time.ZoneId

class NextDailyTest {
    private val london = ZoneId.of("Europe/London")

    private fun at(s: String) =
        LocalDateTime
            .parse(s)
            .atZone(london)
            .toInstant()
            .toEpochMilli()

    /** The reminder due at [due], asked at [now], next fires at [expected]. */
    private fun check(due: String, now: String, expected: String) =
        assertEquals(at(expected), nextDaily(at(due), at(now), london))

    @Test
    fun aFutureTimeIsKept() =
        check(due = "2026-11-27T09:00", now = "2026-11-26T14:00", expected = "2026-11-27T09:00")

    @Test
    fun aTimeJustFiredMovesToTomorrow() =
        check(due = "2026-11-26T09:00", now = "2026-11-26T09:00", expected = "2026-11-27T09:00")

    @Test
    fun daysMissedWhileThePhoneWasOffAreSkipped() =
        check(due = "2026-11-21T18:00", now = "2026-11-26T19:00", expected = "2026-11-27T18:00")

    // Clocks went back on 25 Oct 2026: 24 hours after 09:00 BST is 08:00 GMT.
    @Test
    fun theClockTimeSurvivesTheEndOfSummerTime() =
        check(due = "2026-10-24T09:00", now = "2026-10-24T10:00", expected = "2026-10-25T09:00")
}
