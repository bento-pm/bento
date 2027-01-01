-- The filters of the saved views become groups of conditions (#404, ADR-0052). One group, all of whose conditions must
-- hold: what the lists by property meant. A state is now named by its id, so that renaming it empties no view.

CREATE FUNCTION pg_temp.condition(property text, vals jsonb) RETURNS jsonb LANGUAGE sql AS $$
    SELECT CASE WHEN jsonb_typeof(vals) IS DISTINCT FROM 'array' OR vals = '[]' THEN '[]'::jsonb
                ELSE jsonb_build_array(jsonb_build_object(
                    'property', property,
                    'op', CASE jsonb_array_length(vals) WHEN 1 THEN 'is' ELSE 'any_of' END,
                    'values', vals)) END
$$;

WITH read AS (
    SELECT v.id,
           -- A state that is gone keeps no issue, as before: no state has this id.
           pg_temp.condition('state', (
               SELECT jsonb_agg(COALESCE(s.id, '00000000-0000-0000-0000-000000000000')::text ORDER BY named.at)
               FROM jsonb_array_elements(v.filter->'states') WITH ORDINALITY AS named(state, at)
               LEFT JOIN workflow_states s ON s.team_id = v.team_id AND s.name = named.state->>'name'
                                          AND s.category = named.state->>'category'))
           || pg_temp.condition('priority', v.filter->'priorities')
           || pg_temp.condition('assignee', v.filter->'assignees')
           || pg_temp.condition('label', v.filter->'labels')
           || pg_temp.condition('ci', v.filter->'ci')
           || CASE WHEN v.filter->>'recurring_task' IS NULL THEN '[]'::jsonb
                   WHEN v.filter->>'recurring_task' = 'any'
                       THEN '[{"property": "recurring_task", "op": "not_empty"}]'::jsonb
                   ELSE pg_temp.condition('recurring_task', jsonb_build_array(v.filter->'recurring_task')) END
               AS conditions
    FROM saved_views v)
UPDATE saved_views v
SET filter = v.filter - ARRAY['states', 'priorities', 'assignees', 'labels', 'ci', 'recurring_task']
    || CASE WHEN read.conditions = '[]' THEN '{}'::jsonb
            ELSE jsonb_build_object('conditions', jsonb_build_object('join', 'and', 'groups', jsonb_build_array(
                jsonb_build_object('join', 'and', 'conditions', read.conditions)))) END
FROM read
WHERE read.id = v.id AND NOT v.filter ? 'conditions';

DROP FUNCTION pg_temp.condition(text, jsonb);
