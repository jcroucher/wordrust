<?php
// Content for the Table of Contents Plus scenarios: a page long enough for
// the automatic table (four headings or more), and one too short for it.
$long = '';
foreach ( array( 'Getting there', 'Where to stay', 'What to eat', 'Things to see', 'Going home' ) as $i => $h ) {
	$long .= "<!-- wp:heading -->\n<h2 class=\"wp-block-heading\">$h</h2>\n<!-- /wp:heading -->\n\n<!-- wp:paragraph -->\n<p>Paragraph $i about $h.</p>\n<!-- /wp:paragraph -->\n\n";
}
wp_insert_post( array( 'post_type' => 'page', 'post_title' => 'Long page', 'post_name' => 'long-page', 'post_status' => 'publish', 'post_content' => $long ) );
wp_insert_post( array( 'post_type' => 'page', 'post_title' => 'Short page', 'post_name' => 'short-page', 'post_status' => 'publish', 'post_content' => "<!-- wp:heading -->\n<h2 class=\"wp-block-heading\">Only one</h2>\n<!-- /wp:heading -->" ) );
